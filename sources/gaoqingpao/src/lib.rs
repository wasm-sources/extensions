#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{PostContentDto, PostDto, TermDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.gaoqingpao.com";
const API_URL: &str = "https://www.gaoqingpao.com/wp-json/wp/v2";
const IMAGE_BASE_URL: &str = "https://img.gaoqingpao.com/";
const SOURCE_ID: i64 = 236_739_059_178_218_146;
const SOURCE_NAME: &str = "Gaoqingpao";
const PAGE_SIZE: usize = 30;
const TAG_PAGE_SIZE: usize = 10;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const FILTER_NAME: &str = "分类";
const FILTER_ALL: &str = "全部";
const LIST_FIELDS: &str = "id%2Ctitle%2Ccontent";
const DETAILS_QUERY: &str =
    "_embed=wp%3Aterm&_fields=id%2Ctitle%2Ccontent%2Cdate_gmt%2C_links.wp%3Aterm%2C_embedded";
const CATEGORY_QUERY: &str = "_fields=id%2Cname%2Cslug";

pub struct Gaoqingpao {
    info: SourceInfo,
    net: Net,
    categories: Mutex<Option<Vec<TermDto>>>,
}

impl Gaoqingpao {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            categories: Mutex::new(None),
        }
    }

    fn cached_categories(&self) -> Option<Vec<TermDto>> {
        self.categories.lock().ok().and_then(|terms| terms.clone())
    }

    fn store_categories(&self, terms: Vec<TermDto>) {
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(terms);
        }
    }

    async fn get_post(&self, id: &str) -> Result<PostDto, SourceError> {
        let url = format!("{}?{DETAILS_QUERY}", api_path(&["posts", id])?);
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_categories(&self, slug: Option<&str>) -> Result<Vec<TermDto>, SourceError> {
        let query = slug.map_or_else(
            || CATEGORY_QUERY.to_owned(),
            |slug| format!("slug={slug}&{CATEGORY_QUERY}"),
        );
        let url = format!("{API_URL}/categories?{query}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_posts(
        &self,
        page: i32,
        query: &str,
        category: Option<i64>,
    ) -> Result<MangasPage, SourceError> {
        let mut url =
            format!("{API_URL}/posts?page={page}&per_page={PAGE_SIZE}&_fields={LIST_FIELDS}");
        if !query.is_empty() {
            url.push_str("&search=");
            url.push_str(&encode_query_value(query));
            url.push_str("&search_columns=post_title");
        }
        if let Some(id) = category {
            url.push_str("&categories=");
            url.push_str(&id.to_string());
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        let total_pages: i32 = response
            .header("x-wp-totalpages")
            .and_then(|value| value.trim().parse().ok())
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))?;
        let posts: Vec<PostDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let image_base = image_base_url()?;
        let mangas = posts
            .iter()
            .map(|post| post.to_smanga(&image_base))
            .collect();
        let has_next_page = posts.len() == PAGE_SIZE && page < total_pages;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_tag_page(&self, slug: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page > 1 {
            format!("{BASE_URL}/tag/{slug}/page/{page}/")
        } else {
            format!("{BASE_URL}/tag/{slug}/")
        };
        let response = self.net.send(Request::get(url)).await?;
        if response.code == 404 && page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        if !(200..300).contains(&response.code) {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let doc = Html::parse_document(&response.text());
        let item_sel = selector("li.item")?;
        let link_sel = selector("h2.item-title a")?;
        let image_sel = selector(".item-img img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing item link".to_owned()))?;
            let href = link
                .value()
                .attr("href")
                .and_then(|href| base.join(href).ok())
                .ok_or_else(|| SourceError::Other("missing item href".to_owned()))?;
            let id = post_id(href.path())
                .ok_or_else(|| SourceError::Other("missing post id".to_owned()))?;
            let thumbnail_url = item
                .select(&image_sel)
                .next()
                .and_then(|image| attr_url(&base, image, "src"));
            mangas.push(SManga {
                url: id.to_owned(),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = doc
            .select(&selector(".pagination a.next")?)
            .next()
            .is_some()
            && mangas.len() == TAG_PAGE_SIZE;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_category_page(&self, slug: &str, page: i32) -> Result<MangasPage, SourceError> {
        let Some(category) = self.get_categories(Some(slug)).await?.first().cloned() else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        self.get_posts(page, "", Some(category.id)).await
    }

    async fn get_mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let path = url.path();
        if post_id(path).is_some() {
            let id = post_id(path).unwrap_or_default();
            let manga = self.get_manga_by_url(url, id).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments.filter(|segment| !segment.is_empty()).collect()
        });
        if segments.len() > 2
            && *segments
                .get(segments.len() - 2)
                .ok_or(SourceError::NotFound)?
                == "page"
        {
            segments.truncate(segments.len() - 2);
        }
        match segments.as_slice() {
            ["tag", slug] => self.get_tag_page(slug, page).await,
            [slug] => self.get_category_page(slug, page).await,
            _ => Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            }),
        }
    }

    async fn get_manga_by_url(&self, _url: &Url, id: &str) -> Result<Option<SManga>, SourceError> {
        let post = self.get_post(id).await?;
        let image_base = image_base_url()?;
        let mut manga = post.to_smanga(&image_base);
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_categories(&self) -> Result<(), SourceError> {
        let terms = self.get_categories(None).await?;
        self.store_categories(terms);
        Ok(())
    }

    fn category_filter(terms: &[TermDto]) -> Filter {
        let mut values = vec![FILTER_ALL.to_owned()];
        values.extend(terms.iter().map(|term| term.name.clone()));
        Filter::Select {
            name: FILTER_NAME.to_owned(),
            values,
            default: 0,
        }
    }

    fn selected_category(&self, filters: &[FilterChange]) -> Option<i64> {
        let terms = self.cached_categories()?;
        let index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())?;
        if index == 0 {
            return None;
        }
        terms.get(index - 1).map(|term| term.id)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Gaoqingpao {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(terms) = self.cached_categories() {
            return Ok(vec![Self::category_filter(&terms)]);
        }
        let _preload = self.fetch_categories().await;
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        self.get_posts(page, "", None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            return self.get_mangas_by_url(&url, page).await;
        }
        let category = self.selected_category(filters);
        self.get_posts(page, query, category).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let post = self.get_post(&manga.url).await?;
        let image_base = image_base_url()?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Gallery".to_owned(),
            date_upload: post.date_gmt.as_deref().map_or(0, parse_date),
            ..SChapter::default()
        };
        let mut details = post.to_smanga(&image_base);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/g{}.html", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/g{}.html", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}?_fields=content", api_path(&["posts", &chapter.url])?);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let post: PostContentDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let image_base = image_base_url()?;
        Ok(post
            .content
            .image_urls(&image_base)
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
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn image_base_url() -> Result<Url, SourceError> {
    Url::parse(IMAGE_BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
}

fn api_path(segments: &[&str]) -> Result<String, SourceError> {
    let mut url = Url::parse(API_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?;
        for segment in segments {
            path.push(segment);
        }
    }
    Ok(url.into())
}

fn post_id(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/g")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let id = rest.strip_suffix(".html")?;
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then_some(id)
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    match element.value().attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).ok().map(Into::into),
        _ => None,
    }
}

fn parse_date(value: &str) -> i64 {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'!'
            | b'$'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b':'
            | b'@'
            | b'/'
            | b'?' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_local_date_time_as_utc() {
        assert_eq!(parse_date("2016-11-12T16:00:00"), 1_478_966_400_000);
    }

    #[test]
    fn unparsed_dates_are_zero() {
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn post_ids_come_from_gallery_paths() {
        assert_eq!(post_id("/g83755.html"), Some("83755"));
        assert_eq!(post_id("/g83755.html/"), Some("83755"));
        assert_eq!(post_id("/tag/foo"), None);
        assert_eq!(post_id("/gabc.html"), None);
    }

    #[test]
    fn path_segments_encode_slashes() {
        assert_eq!(
            api_path(&["posts", "83755"]).unwrap(),
            format!("{API_URL}/posts/83755")
        );
        assert_eq!(
            api_path(&["posts", "/zzzz-missing"]).unwrap(),
            format!("{API_URL}/posts/%2Fzzzz-missing")
        );
    }

    #[test]
    fn query_values_use_percent_twenty_for_spaces() {
        assert_eq!(encode_query_value("love"), "love");
        assert_eq!(encode_query_value("two words"), "two%20words");
    }
}
