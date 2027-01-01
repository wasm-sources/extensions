#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod html;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::date_from_url;
use crate::dto::Post;
use crate::html::{
    abs_url, elements_text, img_src, jsoup_text, selector, strip_domain, unescape_entities,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://everia.club";
const PER_PAGE: i32 = 20;
const EMBED_VALUE: &str = "wp:featuredmedia";
const CATEGORY_POSITION: i32 = 2;
const TAGS_HINT: &str = "Tap 'Reset' to load filters";

const DEFAULT_CATEGORIES: &[(&str, &str)] = &[
    ("Any", ""),
    ("China", "42"),
    ("Cosplay", "7"),
    ("Japan", "2"),
    ("Korea", "11"),
    ("Thailand", "1984"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct EveriaClub {
    info: SourceInfo,
    net: Net,
}

impl EveriaClub {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_698_513_740_234_984_368,
                name: "Everia.club".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Everia.club ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn query(params: &[(&str, String)]) -> String {
        params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&")
    }

    fn posts_url(page: i32, search: Option<&str>, categories: Option<&str>) -> String {
        let mut params: Vec<(&str, String)> = vec![
            ("page", page.to_string()),
            ("per_page", PER_PAGE.to_string()),
            ("_embed", EMBED_VALUE.to_owned()),
        ];
        if let Some(query) = search {
            params.push(("search", query.to_owned()));
        }
        if let Some(category) = categories {
            params.push(("categories", category.to_owned()));
        }
        format!("{BASE_URL}/wp-json/wp/v2/posts?{}", Self::query(&params))
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    fn absolute(path: &str) -> Result<String, SourceError> {
        Url::parse(&format!("{BASE_URL}{path}"))
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.get(url).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn popular_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_css = selector(".wli_popular_posts-class li")?;
        let img_css = selector("img")?;
        let h3_css = selector("h3")?;
        let link_css = selector("h3 > a")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_css) {
            let thumbnail_url = item.select(&img_css).next().map(img_src);
            let title = elements_text(item.select(&h3_css));
            let url = item
                .select(&link_css)
                .next()
                .map_or_else(String::new, |link| abs_url(base, link, "href"));
            mangas.push(make_manga(title, &strip_domain(&url), thumbnail_url));
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn posts_page(response: &Response, page: i32) -> Result<MangasPage, SourceError> {
        let total_pages = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-wp-totalpages"))
            .and_then(|(_, value)| value.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let posts: Vec<Post> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let mangas = posts
            .iter()
            .map(|post| {
                make_manga(
                    unescape_entities(&post.title.rendered),
                    &strip_domain(&post.link),
                    post.thumbnail(),
                )
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page < total_pages,
        })
    }

    fn html_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_css = selector("#blog-entries > article, #content > article")?;
        let img_css = selector("img")?;
        let title_css = selector(".entry-title")?;
        let link_css = selector(".entry-title > a")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_css) {
            let thumbnail_url = item.select(&img_css).next().map(img_src);
            let title = elements_text(item.select(&title_css));
            let url = item
                .select(&link_css)
                .next()
                .map_or_else(String::new, |link| abs_url(base, link, "href"));
            mangas.push(make_manga(title, &strip_domain(&url), thumbnail_url));
        }
        let next_css = selector(".next")?;
        let has_next_page = doc.select(&next_css).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let segments: Vec<String> = url
            .path_segments()
            .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
        let non_empty: Vec<&str> = segments
            .iter()
            .map(String::as_str)
            .filter(|segment| !segment.is_empty())
            .collect();
        if url.host_str() != base.host_str() || non_empty.is_empty() {
            return Ok(MangasPage::default());
        }
        let first = *non_empty
            .first()
            .ok_or_else(|| SourceError::Other("invalid non_empty index".to_owned()))?;
        if first != "category" && first != "tag" {
            let (doc, _) = self.get_doc(url.as_str()).await?;
            let title_css = selector(".entry-title")?;
            let title = doc
                .select(&title_css)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("Title is mandatory".to_owned()))?;
            let img_css = selector(".entry-content img")?;
            let thumbnail_url = doc.select(&img_css).next().map(img_src);
            let manga = make_manga(title, url.path(), thumbnail_url);
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let mut list = url.clone();
        let mut path: Vec<String> = segments;
        if let Some(index) = path.iter().position(|segment| segment == "page") {
            if index + 1 < path.len() {
                *path.get_mut(index + 1).ok_or(SourceError::NotFound)? = page.to_string();
            } else {
                path.push(page.to_string());
            }
        } else {
            if path.last().is_some_and(String::is_empty) {
                path.pop();
            }
            path.push("page".to_owned());
            path.push(page.to_string());
        }
        list.set_path(&format!("/{}", path.join("/")));
        let (doc, base) = self.get_doc(list.as_str()).await?;
        Self::html_mangas_page(&doc, &base)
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

fn make_manga(title: String, url: &str, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url: url.to_owned(),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn images_of(doc: &Html) -> Result<Vec<String>, SourceError> {
    let css = selector(".entry-content img")?;
    Ok(doc
        .select(&css)
        .filter(|image| !inside_noscript(*image))
        .map(img_src)
        .collect())
}

fn inside_noscript(image: ElementRef<'_>) -> bool {
    image
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|element| element.value().name() == "noscript")
}

#[async_trait]
impl Source for EveriaClub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Category filter can be combined with search.".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: DEFAULT_CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: TAGS_HINT.to_owned(),
            },
        ])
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&Self::absolute("/")?).await?;
        Self::popular_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.get(&Self::posts_url(page, None, None)).await?;
        Self::posts_page(&response, page)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = Url::parse(query.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
        {
            return self.mangas_by_url(&url, page).await;
        }
        let category = filters
            .iter()
            .find(|change| change.position == CATEGORY_POSITION)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|index| DEFAULT_CATEGORIES.get(index))
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty());
        let search = (!query.is_empty()).then_some(query);
        let response = self.get(&Self::posts_url(page, search, category)).await?;
        Self::posts_page(&response, page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self.get(&Self::absolute(&manga.url)?).await?;
        let response_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let title_css = selector(".entry-title")?;
        let title = elements_text(doc.select(&title_css));
        let tag_css = selector(".post-tags > a")?;
        let genre = doc
            .select(&tag_css)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let mut details = manga;
        details.title = Some(title.clone());
        details.description = Some(title);
        details.genre = Some(genre);
        details.status = 2;
        details.initialized = true;
        let canonical_css = selector("link[rel=\"canonical\"]")?;
        let canonical = doc
            .select(&canonical_css)
            .next()
            .map_or(response_url, |link| {
                link.attr("href").unwrap_or("").to_owned()
            });
        let chapter = SChapter {
            url: strip_domain(&canonical),
            name: "Gallery".to_owned(),
            chapter_number: -2.0,
            scanlator: None,
            date_upload: date_from_url(&canonical),
            memo: Map::new(),
            ..Default::default()
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (links, mut urls) = {
            let (doc, base) = self.get_doc(&Self::absolute(&chapter.url)?).await?;
            let page_css = selector(".page-links a.post-page-numbers")?;
            let mut links: Vec<String> = Vec::new();
            for link in doc.select(&page_css) {
                let url = abs_url(&base, link, "href");
                if !links.contains(&url) {
                    links.push(url);
                }
            }
            let urls = images_of(&doc)?;
            (links, urls)
        };
        for url in links {
            let (page_doc, _) = self.get_doc(&url).await?;
            urls.extend(images_of(&page_doc)?);
        }
        let mut seen: Vec<String> = Vec::new();
        let mut pages = Vec::new();
        for url in urls {
            if url.is_empty() || url.starts_with("data:image") || seen.contains(&url) {
                continue;
            }
            seen.push(url.clone());
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            });
        }
        Ok(pages)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_posts_request() {
        assert_eq!(
            EveriaClub::posts_url(1, None, None),
            "https://everia.club/wp-json/wp/v2/posts?page=1&per_page=20&_embed=wp%3Afeaturedmedia"
        );
        assert_eq!(
            EveriaClub::posts_url(2, Some("love"), Some("42")),
            "https://everia.club/wp-json/wp/v2/posts?page=2&per_page=20&_embed=wp%3Afeaturedmedia&search=love&categories=42"
        );
    }
}
