#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod html;
mod parse;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::Post;
use crate::parse::{chapter_from_post, image_urls, list_manga_from_post, manga_from_post};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.4khd.com";
const PAGE_SIZE: i32 = 20;
const SORT_POPULAR: &str = "modified";
const SORT_DATE: &str = "date";
const POST_ID_QUERY: &str = "post_id";
const DEEPLINK_HOSTS: &[&str] = &["4khd.com", "www.4khd.com"];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static SLUG_PATH_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/([^/]+)\.html(?:/\d+)?/?$").ok());
static CONTENT_PATH_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^/content/").ok());

pub struct FourKHD {
    info: SourceInfo,
    net: Net,
}

impl FourKHD {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_501_663_152_246_384_585,
                name: "4KHD".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("4KHD ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn query(params: &[(&str, &str)]) -> String {
        params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&")
    }

    fn posts_url(page: i32, orderby: &str, search: Option<&str>) -> String {
        let mut params: Vec<(&str, String)> = vec![
            ("rest_route", "/wp/v2/posts".to_owned()),
            ("page", page.to_string()),
            ("per_page", PAGE_SIZE.to_string()),
            ("_embed", "1".to_owned()),
            ("orderby", orderby.to_owned()),
        ];
        if let Some(query) = search {
            params.push(("search", query.to_owned()));
        }
        let pairs: Vec<(&str, &str)> = params
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        format!("{BASE_URL}/index.php?{}", Self::query(&pairs))
    }

    fn slug_from_path(path: &str) -> String {
        if let Some(group) = SLUG_PATH_RE
            .as_ref()
            .and_then(|regex| regex.captures(path))
            .and_then(|captures| captures.get(1))
            .map(|group| group.as_str().to_owned())
            && !group.trim().is_empty()
        {
            return group;
        }
        let last_segment = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        last_segment
            .split_once(".html")
            .map_or(last_segment, |(head, _)| head)
            .to_owned()
    }

    fn post_by_path_request_url(
        path: &str,
        memo: &serde_json::Map<String, Value>,
    ) -> Result<String, SourceError> {
        let full = Url::parse(&format!("{BASE_URL}{path}"))
            .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))?;
        let post_id = full
            .query_pairs()
            .find(|(key, _)| key == POST_ID_QUERY)
            .and_then(|(_, value)| value.parse::<i64>().ok())
            .or_else(|| memo.get(POST_ID_QUERY).and_then(Value::as_i64));
        let route = post_id.map_or_else(
            || "/wp/v2/posts".to_owned(),
            |id| format!("/wp/v2/posts/{id}"),
        );
        let mut params: Vec<(&str, String)> =
            vec![("rest_route", route), ("_embed", "1".to_owned())];
        if post_id.is_none() {
            let slug = Self::slug_from_path(full.path());
            if slug.trim().is_empty() {
                let trimmed = full.path().trim_matches('/');
                let tail = trimmed.rsplit('/').next().unwrap_or("");
                let fallback = if tail.trim().is_empty() {
                    full.path()
                } else {
                    tail
                };
                if !fallback.trim().is_empty() {
                    params.push(("search", fallback.to_owned()));
                }
            } else {
                params.push(("slug", slug));
            }
        }
        let pairs: Vec<(&str, &str)> = params
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        Ok(format!("{BASE_URL}/index.php?{}", Self::query(&pairs)))
    }

    fn frontend_post_url(path: &str) -> String {
        let Ok(full) = Url::parse(&format!("{BASE_URL}{path}")) else {
            return format!("{BASE_URL}{path}");
        };
        let encoded_path = full.path();
        if CONTENT_PATH_RE
            .as_ref()
            .is_some_and(|regex| regex.is_match(encoded_path))
        {
            let head = encoded_path.split('?').next().unwrap_or(encoded_path);
            return format!("{BASE_URL}{head}");
        }
        if let Some((_, post_id)) = full.query_pairs().find(|(key, _)| key == POST_ID_QUERY) {
            return format!("{BASE_URL}/?p={}", Self::encode(&post_id));
        }
        format!("{BASE_URL}/{}", encoded_path.trim_start_matches('/'))
    }

    fn deeplink_slug(url: &Url) -> Option<String> {
        let host = url.host_str()?.to_lowercase();
        if !DEEPLINK_HOSTS.contains(&host.as_str()) {
            return None;
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(|segments| {
            segments
                .filter(|segment| !segment.trim().is_empty())
                .collect()
        });
        if segments.len() < 3 || *segments.first()? != "content" {
            return None;
        }
        let last = *segments.last()?;
        let slug_segment = if segments.len() >= 4 && last.chars().all(|c| c.is_ascii_digit()) {
            *segments.get(segments.len() - 2)?
        } else {
            last
        };
        let slug = slug_segment.split_once(".html")?.0;
        (!slug.trim().is_empty()).then(|| slug.to_owned())
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    fn parse_posts(response: &Response) -> Result<Vec<Post>, SourceError> {
        let value: Value = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let posts: Vec<Post> = match value {
            Value::Array(_) => serde_json::from_value(value),
            single @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)) => serde_json::from_value(single).map(|post| vec![post]),
        }
        .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(posts)
    }

    fn to_page(response: &Response, page: i32) -> Result<MangasPage, SourceError> {
        let total_pages = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-wp-totalpages"))
            .and_then(|(_, value)| value.trim().parse::<i32>().ok())
            .unwrap_or(page);
        let posts = Self::parse_posts(response)?;
        let mangas = posts
            .iter()
            .filter_map(|post| list_manga_from_post(post, BASE_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page < total_pages,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(slug) = Self::deeplink_slug(url) else {
            return Ok(None);
        };
        let request_url = format!(
            "{BASE_URL}/index.php?{}",
            Self::query(&[
                ("rest_route", "/wp/v2/posts"),
                ("slug", slug.as_str()),
                ("_embed", "1"),
            ])
        );
        let response = self.get(&request_url).await?;
        let posts = Self::parse_posts(&response)?;
        Ok(posts
            .iter()
            .find_map(|post| list_manga_from_post(post, BASE_URL)))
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
impl Source for FourKHD {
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
        let response = self.get(&Self::posts_url(page, SORT_POPULAR, None)).await?;
        Self::to_page(&response, page)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.get(&Self::posts_url(page, SORT_DATE, None)).await?;
        Self::to_page(&response, page)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = Url::parse(query.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
        {
            return Ok(match self.manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let search = (!query.trim().is_empty()).then_some(query);
        let response = self.get(&Self::posts_url(page, SORT_DATE, search)).await?;
        Self::to_page(&response, page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::post_by_path_request_url(&manga.url, &manga.memo)?;
        let response = self.get(&url).await?;
        let posts = Self::parse_posts(&response)?;
        let post = posts
            .first()
            .ok_or_else(|| SourceError::Other("Missing post details from API".to_owned()))?;
        Ok(MangaUpdate {
            manga: manga_from_post(post, BASE_URL),
            chapters: vec![chapter_from_post(post)],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| Self::frontend_post_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::frontend_post_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::post_by_path_request_url(&chapter.url, &chapter.memo)?;
        let response = self.get(&url).await?;
        let posts = Self::parse_posts(&response)?;
        let html = posts
            .first()
            .map_or_else(String::new, |post| post.content.rendered.clone());
        Ok(image_urls(&html, BASE_URL)
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
            FourKHD::posts_url(2, SORT_POPULAR, None),
            "https://www.4khd.com/index.php?rest_route=%2Fwp%2Fv2%2Fposts&page=2&per_page=20&_embed=1&orderby=modified"
        );
        assert!(
            FourKHD::posts_url(1, SORT_DATE, Some("two words")).ends_with("&search=two%20words")
        );
    }

    #[test]
    fn builds_the_post_request_from_the_path_or_the_memo() {
        let empty = serde_json::Map::new();
        assert_eq!(
            FourKHD::post_by_path_request_url("/content/06/a-b.html?post_id=42", &empty)
                .expect("url"),
            "https://www.4khd.com/index.php?rest_route=%2Fwp%2Fv2%2Fposts%2F42&_embed=1"
        );
        let mut memo = serde_json::Map::new();
        memo.insert("post_id".to_owned(), Value::from(75149));
        assert_eq!(
            FourKHD::post_by_path_request_url("/content/06/a-b.html", &memo).expect("url"),
            "https://www.4khd.com/index.php?rest_route=%2Fwp%2Fv2%2Fposts%2F75149&_embed=1"
        );
        assert_eq!(
            FourKHD::post_by_path_request_url("/content/06/a-b.html", &empty).expect("url"),
            "https://www.4khd.com/index.php?rest_route=%2Fwp%2Fv2%2Fposts&_embed=1&slug=a-b"
        );
    }

    #[test]
    fn reads_the_slug_from_a_post_path() {
        assert_eq!(FourKHD::slug_from_path("/content/06/a-b.html"), "a-b");
        assert_eq!(FourKHD::slug_from_path("/content/06/a-b.html/2/"), "a-b");
        assert_eq!(FourKHD::slug_from_path("/content/06/a-b"), "a-b");
    }

    #[test]
    fn builds_the_frontend_url() {
        assert_eq!(
            FourKHD::frontend_post_url("/content/06/a-b.html"),
            "https://www.4khd.com/content/06/a-b.html"
        );
        assert_eq!(
            FourKHD::frontend_post_url("/?post_id=42"),
            "https://www.4khd.com/?p=42"
        );
        assert_eq!(
            FourKHD::frontend_post_url("/x/y"),
            "https://www.4khd.com/x/y"
        );
    }

    #[test]
    fn reads_the_deeplink_slug() {
        let url = Url::parse("https://www.4khd.com/content/06/a-b.html").expect("url");
        assert_eq!(FourKHD::deeplink_slug(&url).as_deref(), Some("a-b"));
        let paged = Url::parse("https://4khd.com/content/06/a-b.html/2").expect("url");
        assert_eq!(FourKHD::deeplink_slug(&paged).as_deref(), Some("a-b"));
        let other = Url::parse("https://example.com/content/06/a-b.html").expect("url");
        assert_eq!(FourKHD::deeplink_slug(&other), None);
    }
}
