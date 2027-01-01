#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.comicsgate.net";
const SOURCE_ID: i64 = 8_305_275_160_230_214_656;
const POSTS_PATH: &str = "/home/wp-json/wp/v2/posts";
const MAGAZINE_CATEGORY: &str = "21";
const POST_FIELDS: &str = "link,title,content,date_gmt";
const SHARE_CLASS: &str = "hupso-share-buttons";

pub struct ComicsGate {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct Post {
    link: String,
    title: Rendered,
    content: Rendered,
    date_gmt: String,
}

impl ComicsGate {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ComicsGate".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ComicsGate ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn posts_url() -> Result<Url, SourceError> {
        Url::parse(&format!("{BASE_URL}{POSTS_PATH}"))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_issues(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = Self::posts_url()?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("categories", MAGAZINE_CATEGORY);
            pairs.append_pair("per_page", "20");
            pairs.append_pair("page", &page.to_string());
            if !query.is_empty() {
                pairs.append_pair("search", query);
            }
            pairs.append_pair("_fields", POST_FIELDS);
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let total_pages = header_value(&response, "X-WP-TotalPages")
            .ok_or_else(|| SourceError::Other("missing X-WP-TotalPages".to_owned()))?
            .parse::<i32>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = parse_posts(&response.body)?
            .iter()
            .map(post_to_manga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: page < total_pages,
        })
    }

    async fn get_post(&self, slug: &str) -> Result<Option<Post>, SourceError> {
        let mut url = Self::posts_url()?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("categories", MAGAZINE_CATEGORY);
            pairs.append_pair("slug", slug);
            pairs.append_pair("_fields", POST_FIELDS);
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        Ok(parse_posts(&response.body)?.into_iter().next())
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_posts(body: &[u8]) -> Result<Vec<Post>, SourceError> {
    serde_json::from_slice(body).map_err(|error| SourceError::Other(error.to_string()))
}

fn html_unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = input.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

fn body_element(rendered: &str) -> Html {
    Html::parse_fragment(rendered)
}

fn reader_path(body: &Html, base: &Url) -> Option<String> {
    let frame_sel = Selector::parse(r#"iframe[src*="/bonus/comics/"]"#).ok()?;
    let src = body.select(&frame_sel).next()?.attr("src")?;
    let parsed = base.join(src.trim()).ok()?;
    let path = parsed.path();
    let parent = path.rsplit_once('/').map_or(path, |(head, _)| head);
    Some(format!("{parent}/"))
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

fn is_blocked(element: ElementRef<'_>, blocked: &Selector) -> bool {
    let tag = element.value().name();
    if matches!(tag, "iframe" | "img" | "script") {
        return true;
    }
    if tag == "a"
        && element
            .attr("href")
            .is_some_and(|href| href.contains("/phpbbx/"))
    {
        return true;
    }
    element.select(blocked).next().is_some()
}

fn description_markdown(post: &Post, body: &Html) -> Result<Option<String>, SourceError> {
    let base = Url::parse(&post.link).map_err(|error| SourceError::Other(error.to_string()))?;
    let blocked = selector(r#"iframe, img, script, a[href*="/phpbbx/"]"#)?;
    let mut parts = Vec::new();
    for child in body.root_element().children().filter_map(ElementRef::wrap) {
        if has_class(child, SHARE_CLASS) || is_blocked(child, &blocked) {
            continue;
        }
        parts.push(element_to_markdown(child, &base));
    }
    let joined = parts.join("\n\n");
    let trimmed = joined.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

fn post_to_manga(post: &Post) -> Result<SManga, SourceError> {
    let body = body_element(&post.content.rendered);
    let link = Url::parse(post.link.trim())
        .map_err(|error| SourceError::Other(format!("invalid link {}: {error}", post.link)))?;
    let thumbnail_url = reader_path(&body, &link).map(|path| format!("{BASE_URL}{path}l/1.jpg"));
    Ok(SManga {
        url: link.path().to_owned(),
        title: Some(html_unescape(&post.title.rendered)),
        thumbnail_url,
        description: description_markdown(post, &body)?,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn parse_datetime(raw: &str) -> i64 {
    let text = raw.trim();
    let main = text.split('.').next().unwrap_or(text);
    let Ok(naive) = NaiveDateTime::parse_from_str(main, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(main, "%Y-%m-%dT%H:%M"))
    else {
        return 0;
    };
    Utc.from_utc_datetime(&naive).timestamp_millis()
}

fn post_to_chapter(post: &Post) -> Result<Option<SChapter>, SourceError> {
    let body = body_element(&post.content.rendered);
    let link = Url::parse(post.link.trim())
        .map_err(|error| SourceError::Other(format!("invalid link {}: {error}", post.link)))?;
    Ok(reader_path(&body, &link).map(|path| SChapter {
        url: path,
        name: "Chapter".to_owned(),
        date_upload: parse_datetime(&post.date_gmt),
        ..SChapter::default()
    }))
}

fn decode_body(body: &[u8]) -> String {
    if let Some(rest) = body.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = body.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(body).into_owned()
}

#[async_trait]
impl Source for ComicsGate {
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
        self.get_issues(page, "").await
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
        self.get_issues(page, query.trim()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let post = self
            .get_post(slug)
            .await?
            .ok_or_else(|| SourceError::Other("missing post".to_owned()))?;
        let mut details = post_to_manga(&post)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = post_to_chapter(&post)?.into_iter().collect();
        Ok(MangaUpdate {
            manga: details,
            chapters,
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
        let reader_url = format!("{BASE_URL}{}", chapter.url);
        let response = self
            .net
            .send(Request::get(format!("{reader_url}setting.xml")))
            .await?
            .success()?;
        let doc = Html::parse_document(&decode_body(&response.body));
        let count_sel = selector("pagecount")?;
        let text: String = doc
            .select(&count_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing pagecount".to_owned()))?
            .text()
            .collect();
        let page_count = text
            .trim()
            .parse::<i32>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((1..=page_count)
            .map(|index| Page {
                index: index - 1,
                url: String::new(),
                image_url: Some(format!("{reader_url}m/{index}.jpg")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn decodes_entity_escaped_titles() {
        assert_eq!(
            html_unescape("A &amp; B &#39;C&#39; &lt;tag&gt;"),
            "A & B 'C' <tag>"
        );
        assert_eq!(html_unescape("plain"), "plain");
    }

    #[test]
    fn finds_the_reader_folder_behind_the_iframe() {
        let body = body_element(
            r#"<p><iframe src="https://www.comicsgate.net/bonus/comics/dani03/"></iframe></p>"#,
        );
        let base = Url::parse("https://www.comicsgate.net/home/2026/08/28/dani3/").unwrap();
        assert_eq!(
            reader_path(&body, &base).as_deref(),
            Some("/bonus/comics/dani03/")
        );
    }

    #[test]
    fn reads_reader_paths_relative_to_the_post() {
        let body = body_element(r#"<iframe src="/bonus/comics/x/page.html"></iframe>"#);
        let base = Url::parse("https://www.comicsgate.net/home/2026/08/28/x/").unwrap();
        assert_eq!(
            reader_path(&body, &base).as_deref(),
            Some("/bonus/comics/x/")
        );
    }

    #[test]
    fn decodes_utf16_settings_documents() {
        let text = "<?xml version=\"1.0\"?><axmag><pagecount>26</pagecount></axmag>";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert!(decode_body(&bytes).contains("<pagecount>26</pagecount>"));
        assert_eq!(decode_body(b"plain"), "plain");
    }

    #[test]
    fn parses_iso_local_datetimes_as_utc() {
        assert_eq!(parse_datetime("2026-08-28T02:22:59"), 1_787_883_779_000);
        assert_eq!(parse_datetime("nope"), 0);
    }
}
