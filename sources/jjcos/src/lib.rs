#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://jjcos.com";
const SOURCE_ID: i64 = 5_763_134_940_669_279_175;
const PAGE_SIZE: usize = 20;

#[derive(Deserialize)]
struct IndexDto {
    posts: Vec<PostDto>,
}

#[derive(Deserialize)]
struct PostDto {
    title: String,
    link: String,
    feature: Option<String>,
    content: Option<String>,
}

pub struct JJCOS {
    info: SourceInfo,
    net: Net,
}

impl JJCOS {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "JJCOS".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("JJCOS ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_index(&self, page: i32, query: Option<&str>) -> Result<Vec<PostDto>, SourceError> {
        let response = self
            .net
            .send(Request::get(index_url(page, query)?))
            .await?
            .success()?;
        let dto: IndexDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid index json: {error}")))?;
        Ok(dto.posts)
    }

    fn to_mangas_page(posts: &[PostDto], page: i32) -> Result<MangasPage, SourceError> {
        let start = usize::try_from(page.max(1) - 1)
            .unwrap_or(usize::MAX)
            .saturating_mul(PAGE_SIZE);
        if start >= posts.len() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let end = (start + PAGE_SIZE).min(posts.len());
        let mangas = posts
            .get(start..end)
            .ok_or_else(|| SourceError::Other("invalid posts index".to_owned()))?
            .iter()
            .map(post_to_manga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: end < posts.len(),
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url.host_str().unwrap_or_default();
        if host != "jjcos.com" && host != "www.jjcos.com" {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first() != Some(&"post") {
            return Ok(None);
        }
        let manga = SManga {
            url: normalize_path(url.path())?,
            ..SManga::default()
        };
        let updated = self
            .fetch_manga_update(manga, Vec::new(), true, false)
            .await?;
        Ok(Some(updated.manga))
    }

    async fn fetch_manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let post_path = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))?
            .path()
            .to_owned();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;

        Self::apply_details(&doc, &base, &post_path, &mut manga)?;

        let overlay = selector(".breadcrumb-item.date-overlay")?;
        let published = doc
            .select(&selector(r#"meta[property="article:published_time"]"#)?)
            .next()
            .map(|meta| meta.attr("content").unwrap_or_default().to_owned())
            .or_else(|| doc.select(&overlay).next().map(jsoup_text));
        let date_upload = parse_date(published.as_deref());

        let chapter = SChapter {
            url: normalize_path(&post_path)?,
            name: "Gallery".to_owned(),
            date_upload,
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    fn apply_details(
        doc: &Html,
        base: &Url,
        post_path: &str,
        manga: &mut SManga,
    ) -> Result<(), SourceError> {
        let title = doc
            .select(&selector("h1.fh5co-article-title")?)
            .next()
            .map(jsoup_text)
            .map(|text| {
                text.strip_suffix(" - JJCOS")
                    .map_or_else(|| text.clone(), str::to_owned)
            })
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
        manga.title = Some(title);

        manga.thumbnail_url = doc
            .select(&selector("#post-content img, article img")?)
            .next()
            .map(|image| abs_url(base, image, "src"));

        let genres: Vec<String> = doc
            .select(&selector(".tag-container a.tag")?)
            .map(|tag| {
                jsoup_text(tag)
                    .strip_prefix('#')
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .filter(|tag| !tag.is_empty())
            .collect();
        let genres = distinct(&genres).join(", ");
        manga.genre = (!genres.is_empty()).then_some(genres);
        manga.status = 2;
        post_path.clone_into(&mut manga.url);
        manga.initialized = true;
        Ok(())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for JJCOS {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let posts = self.get_index(page, None).await?;
        Self::to_mangas_page(&posts, page)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let posts = self.get_index(page, Some(query)).await?;
        let trimmed = query.trim().to_lowercase();
        let filtered: Vec<&PostDto> = if trimmed.is_empty() {
            posts.iter().collect()
        } else {
            posts
                .iter()
                .filter(|post| {
                    post.title.to_lowercase().contains(&trimmed)
                        || post
                            .content
                            .as_deref()
                            .is_some_and(|content| content.to_lowercase().contains(&trimmed))
                })
                .collect()
        };
        let owned: Vec<PostDto> = filtered
            .into_iter()
            .map(|post| PostDto {
                title: post.title.clone(),
                link: post.link.clone(),
                feature: post.feature.clone(),
                content: post.content.clone(),
            })
            .collect();
        Self::to_mangas_page(&owned, page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga, chapters, fetch_details, fetch_chapters)
            .await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let sel = selector("#post-content img, article #post-content img, article p img")?;
        let mut urls: Vec<String> = Vec::new();
        for image in doc.select(&sel) {
            let src = abs_url(&base, image, "src");
            let url = if src.is_empty() {
                abs_url(&base, image, "data-src")
            } else {
                src
            };
            let url = url.trim().to_owned();
            if !url.is_empty() && !urls.contains(&url) {
                urls.push(url);
            }
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        if let Some(url) = page.image_url.as_ref().filter(|url| !url.is_empty()) {
            return Ok(url.clone());
        }
        if page.url.is_empty() {
            return Err(SourceError::NotFound);
        }
        let response = self
            .net
            .send(Request::get(page.url.clone()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let sel = selector("#post-content img, article img")?;
        let src = doc
            .select(&sel)
            .next()
            .map_or_default(|image| abs_url(&base, image, "src"));
        if src.is_empty() {
            Err(SourceError::NotFound)
        } else {
            Ok(src)
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

fn post_to_manga(post: &PostDto) -> Result<SManga, SourceError> {
    let title = post.title.trim();
    if title.is_empty() {
        return Err(SourceError::Io {
            host_unreachable: false,
        });
    }
    Ok(SManga {
        url: link_to_encoded_path(&post.link)?,
        title: Some(title.to_owned()),
        thumbnail_url: post.feature.clone(),
        status: 2,
        initialized: true,
        ..SManga::default()
    })
}

fn link_to_encoded_path(link: &str) -> Result<String, SourceError> {
    let trimmed = link.trim();
    let end = trimmed.find(['?', '#']).unwrap_or(trimmed.len());
    let sanitized = &trimmed[..end];
    let absolute = if sanitized.starts_with("http://") || sanitized.starts_with("https://") {
        sanitized.to_owned()
    } else if sanitized.starts_with('/') {
        format!("{BASE_URL}{sanitized}")
    } else {
        format!("{BASE_URL}/{sanitized}")
    }
    .replace(' ', "%20");
    let parsed = Url::parse(&absolute).map_err(|_error| SourceError::Io {
        host_unreachable: false,
    })?;
    Ok(parsed.path().to_owned())
}

fn normalize_path(path: &str) -> Result<String, SourceError> {
    let normalized = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let parsed =
        Url::parse(&format!("{BASE_URL}{normalized}")).map_err(|_error| SourceError::Io {
            host_unreachable: false,
        })?;
    Ok(parsed.path().to_owned())
}

fn index_url(page: i32, query: Option<&str>) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/api/index.html"))
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    url.query_pairs_mut().append_pair("page", &page.to_string());
    if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
        url.query_pairs_mut().append_pair("query", query);
    }
    Ok(url.into())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let date_time = parse_date_time(raw);
    if date_time != 0 {
        date_time
    } else {
        parse_date_only(raw)
    }
}

fn parse_date_time(value: &str) -> i64 {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").map_or(0, to_local)
}

fn parse_date_only(value: &str) -> i64 {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_or(0, |date| date.and_hms_opt(0, 0, 0).map_or(0, to_local))
}

fn to_local(naive: NaiveDateTime) -> i64 {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn distinct(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_site_date_formats() {
        let date_time = parse_date(Some("2025-12-27 00:00:00"));
        assert_eq!(date_time % 1000, 0);
        let date_only = parse_date(Some("2024-06-08"));
        assert_eq!(date_only, date_time_of(2024, 6, 8));
        assert_eq!(parse_date(Some("not a date")), 0);
        assert_eq!(parse_date(None), 0);
    }

    fn date_time_of(year: i32, month: u32, day: u32) -> i64 {
        NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map_or(0, to_local)
    }

    #[test]
    fn builds_the_index_url() {
        assert_eq!(
            index_url(2, None).unwrap(),
            "https://jjcos.com/api/index.html?page=2"
        );
        assert_eq!(
            index_url(1, Some("love")).unwrap(),
            "https://jjcos.com/api/index.html?page=1&query=love"
        );
        assert_eq!(
            index_url(1, Some("   ")).unwrap(),
            "https://jjcos.com/api/index.html?page=1"
        );
    }

    #[test]
    fn turns_post_links_into_encoded_paths() {
        assert_eq!(
            link_to_encoded_path("https://jjcos.com/post/A B/").unwrap(),
            "/post/A%20B/"
        );
        assert_eq!(link_to_encoded_path("A B/?x=1#y").unwrap(), "/A%20B/");
        assert_eq!(link_to_encoded_path("/post/a/").unwrap(), "/post/a/");
    }

    #[test]
    fn normalizes_relative_paths() {
        assert_eq!(normalize_path("post/a/").unwrap(), "/post/a/");
        assert_eq!(normalize_path("/post/a/").unwrap(), "/post/a/");
    }

    #[test]
    fn paginates_the_index_posts() {
        let posts: Vec<PostDto> = (0..25)
            .map(|index| PostDto {
                title: format!("Post {index}"),
                link: format!("https://jjcos.com/post/{index}/"),
                feature: None,
                content: None,
            })
            .collect();
        let first = JJCOS::to_mangas_page(&posts, 1).unwrap();
        assert_eq!(first.mangas.len(), 20);
        assert!(first.has_next_page);
        assert_eq!(first.mangas.first().unwrap().url, "/post/0/");
        let second = JJCOS::to_mangas_page(&posts, 2).unwrap();
        assert_eq!(second.mangas.len(), 5);
        assert!(!second.has_next_page);
        let third = JJCOS::to_mangas_page(&posts, 3).unwrap();
        assert_eq!(third.mangas.len(), 0);
        assert!(!third.has_next_page);
    }
}
