#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://airibox.top";
const HOST: &str = "airibox.top";
const NAME: &str = "Airibox";
const SOURCE_ID: i64 = 8_745_980_356_692_752_458;
const IMAGE_SELECTOR: &str = ".wp-block-post-content img";

pub struct Airibox {
    info: SourceInfo,
    net: Net,
}

impl Airibox {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn get_post_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        let post_selector = selector("li.wp-block-post")?;
        let title_selector = selector("h2.wp-block-post-title")?;
        let link_selector = selector("h2 a")?;
        let image_selector = selector(IMAGE_SELECTOR)?;
        let time_selector = selector("time")?;
        let next_selector = selector("a.wp-block-query-pagination-next")?;
        let mut mangas = Vec::new();
        for post in document.select(&post_selector) {
            if post.select(&title_selector).next().is_none() {
                continue;
            }
            let link = post.select(&link_selector).next().ok_or_else(npe)?;
            let title = jsoup_text(link);
            let thumbnail_url = post
                .select(&image_selector)
                .next()
                .map(|image| abs_url(&base, image, "src"));
            let mut memo = Map::new();
            let date = post
                .select(&time_selector)
                .next()
                .and_then(|time| time.attr("datetime"))
                .map_or(Value::Null, |date| Value::String(date.to_owned()));
            memo.insert("date".to_owned(), date);
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(title),
                thumbnail_url,
                memo,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next_selector).next().is_some(),
        })
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        let allowed = segments.is_empty()
            || (segments.len() == 2 && segments.first().copied() == Some("page"));
        if url.host_str() != Some(HOST) || !allowed {
            let mangas = match manga_path(url) {
                Some(path) => {
                    let manga = self
                        .manga_update(
                            SManga {
                                url: path,
                                ..SManga::default()
                            },
                            Vec::new(),
                            true,
                            false,
                        )
                        .await?
                        .manga;
                    vec![manga]
                }
                None => Vec::new(),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let first_page = segments
            .get(1)
            .and_then(|segment| segment.parse::<i32>().ok())
            .unwrap_or(1);
        let mut target = list_url(first_page + page - 1);
        if let Some((_, query)) = url.query_pairs().find(|(key, _)| key == "s") {
            target.push_str("?s=");
            target.push_str(&encode_query(&query));
        }
        self.get_post_list(&target).await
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn percent_decode(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().into_owned()
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn list_url(page: i32) -> String {
    if page > 1 {
        format!("{BASE_URL}/page/{page}/")
    } else {
        format!("{BASE_URL}/")
    }
}

fn encode_query(value: &str) -> String {
    let value = value.trim();
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'%' | 0x00..=0x1F | 0x7F..=0xFF => {
                out.push('%');
                let high = byte >> 4;
                let low = byte & 0x0F;
                out.push(char::from(b"0123456789ABCDEF"[usize::from(high)]));
                out.push(char::from(b"0123456789ABCDEF"[usize::from(low)]));
            }
            _ => out.push(char::from(*byte)),
        }
    }
    out
}

fn lowercase_escapes(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            out.push('%');
            out.push(char::from(bytes[index + 1]).to_ascii_lowercase());
            out.push(char::from(bytes[index + 2]).to_ascii_lowercase());
            index += 3;
        } else {
            out.push(char::from(bytes[index]));
            index += 1;
        }
    }
    out
}

fn manga_path(url: &Url) -> Option<String> {
    if url.host_str() != Some(HOST) {
        return None;
    }
    let segments: Vec<&str> = url
        .path_segments()
        .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
    if segments.len() != 1 {
        return None;
    }
    Some(format!("/{}/", lowercase_escapes(segments[0])))
}

fn canonical_url(path: &str) -> String {
    Url::parse(&format!("{BASE_URL}{path}"))
        .map_or_else(|_| format!("{BASE_URL}{path}"), |url| url.to_string())
}

fn parse_http_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn instant_millis(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for Airibox {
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
        self.get_post_list(&list_url(page)).await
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
        if let Some(url) = parse_http_url(query) {
            return self.mangas_by_url(&url, page).await;
        }
        let mut target = list_url(page);
        target.push_str("?s=");
        target.push_str(&encode_query(query));
        self.get_post_list(&target).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&canonical_url(&manga.url)).await?;
        let images: Vec<ElementRef<'_>> = document.select(&selector(IMAGE_SELECTOR)?).collect();
        let title = document
            .select(&selector("h1.wp-block-post-title")?)
            .next()
            .ok_or_else(npe)
            .map(jsoup_text)?;
        let date = manga
            .memo
            .get("date")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            date_upload: instant_millis(date.as_deref()),
            ..SChapter::default()
        };
        let details = SManga {
            url: manga.url,
            title: Some(title),
            description: Some(format!("{} photos", images.len())),
            thumbnail_url: images.first().map(|image| abs_url(&base, *image, "src")),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&canonical_url(&chapter.url)).await?;
        let image_selector = selector(IMAGE_SELECTOR)?;
        Ok(document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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
            let _ = sender.send(100).await;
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
    fn builds_list_urls() {
        assert_eq!(list_url(1), "https://airibox.top/");
        assert_eq!(list_url(2), "https://airibox.top/page/2/");
    }

    #[test]
    fn decodes_paths_like_java_net_uri() {
        assert_eq!(
            strip_domain("https://airibox.top/jvid-%e7%92%83/"),
            "/jvid-璃/"
        );
        assert_eq!(strip_domain("/relative/path/"), "/relative/path/");
    }

    #[test]
    fn canonicalizes_requests_like_okhttp() {
        assert_eq!(
            canonical_url("/jvid-璃/"),
            "https://airibox.top/jvid-%E7%92%83/"
        );
    }

    #[test]
    fn lowercases_percent_escapes_in_deeplink_segments() {
        assert_eq!(lowercase_escapes("a%2Fb"), "a%2fb");
    }

    #[test]
    fn parses_memo_instants() {
        assert_eq!(
            instant_millis(Some("2026-03-30T02:17:36+00:00")),
            1_774_837_056_000
        );
        assert_eq!(instant_millis(None), 0);
    }
}
