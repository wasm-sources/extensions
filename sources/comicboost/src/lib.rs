mod publus;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic-boost.com";
const CONFIG_FILENAME: &str = "configuration_pack.json";

static AUTHOR_ROLE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(原作|漫画|作画|キャラクター原案|原案)：").ok());

pub struct ComicBoost {
    info: SourceInfo,
    net: Net,
}

impl ComicBoost {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_188_951_475_836_296_058,
                name: "Comic Boost".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Comic Boost ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
    }

    async fn fetch_pages(&self, content_url: String) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(&content_url)
            .map_err(|error| SourceError::Other(format!("invalid content url: {error}")))?;
        let config_url = base
            .join(CONFIG_FILENAME)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(Request::get(config_url.to_string()))
            .await?
            .success()?;
        let root: Value = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let decoded = match root.get("data").and_then(Value::as_str) {
            Some(data) => Some(publus::decode(data, CONFIG_FILENAME)?),
            None => None,
        };
        let config: Value = match &decoded {
            Some(decoded) => serde_json::from_str(&decoded.json)
                .map_err(|error| SourceError::Other(error.to_string()))?,
            None => root,
        };
        let keys = decoded.map_or_else(Vec::new, |decoded| decoded.keys);
        let contents = config
            .get("configuration")
            .and_then(|configuration| configuration.get("contents"))
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SourceError::Other("Configuration not found in decrypted JSON".to_owned())
            })?;
        let mut pages = Vec::with_capacity(contents.len());
        for entry in contents {
            let index = entry.get("index").and_then(Value::as_i64).unwrap_or(0);
            let file = entry
                .get("file")
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other("page entry without file".to_owned()))?;
            let details = page_details(&config, file)?;
            let filename =
                publus::generate_filename(file, &keys, i32::try_from(details.no).unwrap_or(0));
            let image_url = base
                .join(&filename)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let fragment = Fragment {
                file,
                no: details.no,
                ns: nonzero(details.ns),
                ps: nonzero(details.ps),
                rs: nonzero(details.rs),
                bw: nonzero(details.block_width),
                bh: nonzero(details.block_height),
                cw: nonzero(details.width),
                ch: nonzero(details.height),
                k1: keys.first().filter(|key| !key.is_empty()).cloned(),
                k2: keys.get(1).filter(|key| !key.is_empty()).cloned(),
                k3: keys.get(2).filter(|key| !key.is_empty()).cloned(),
                s: details.dummy_width.is_none().then_some(false),
            };
            let json = serde_json::to_string(&fragment)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{image_url}#{json}")),
                music_key: None,
            });
        }
        Ok(pages)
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

struct PageDetails {
    no: i64,
    ns: i64,
    ps: i64,
    rs: i64,
    block_width: i64,
    block_height: i64,
    width: i64,
    height: i64,
    dummy_width: Option<i64>,
}

fn page_details(config: &Value, file: &str) -> Result<PageDetails, SourceError> {
    let page = config
        .get(file)
        .and_then(|entry| entry.get("FileLinkInfo"))
        .and_then(|info| info.get("PageLinkInfoList"))
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|wrapper| wrapper.get("Page"))
        .ok_or_else(|| SourceError::Other(format!("Page config not found for {file}")))?;
    let number = |key: &str| page.get(key).and_then(Value::as_i64);
    let size = page.get("Size");
    Ok(PageDetails {
        no: number("No").unwrap_or(0),
        ns: number("NS").unwrap_or(0),
        ps: number("PS").unwrap_or(0),
        rs: number("RS").unwrap_or(0),
        block_width: number("BlockWidth").unwrap_or(0),
        block_height: number("BlockHeight").unwrap_or(0),
        width: size
            .and_then(|size| size.get("Width"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        height: size
            .and_then(|size| size.get("Height"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        dummy_width: number("DummyWidth"),
    })
}

#[derive(Serialize)]
struct Fragment<'a> {
    file: &'a str,
    no: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    ns: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ps: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rs: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bw: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bh: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cw: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ch: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    k1: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    k2: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    k3: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    s: Option<bool>,
}

fn nonzero(value: i64) -> Option<i64> {
    (value != 0).then_some(value)
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split([' ', '\t', '\n', '\r', '\u{0c}'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_or_none(element: ElementRef<'_>) -> Option<String> {
    let value = text(element);
    if value.is_empty() { None } else { Some(value) }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let value = element.attr(attr).unwrap_or_default().trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

fn strip_base(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn encode_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _formatted = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn parse_tokyo_date(value: Option<&str>) -> i64 {
    let Some(text) = value else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y/%m/%d") else {
        return 0;
    };
    FixedOffset::east_opt(9 * 3600).map_or(0, |offset| {
        date.and_hms_opt(0, 0, 0).map_or(0, |naive| {
            offset
                .from_local_datetime(&naive)
                .single()
                .map_or(0, |instant| instant.timestamp_millis())
        })
    })
}

fn to_mangas_page(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let selector = parse_selector(".book-list-item")?;
    let link_selector = parse_selector(".book-list-item-thum-wrapper")?;
    let title_selector = parse_selector(".title")?;
    let image_selector = parse_selector("img.thum")?;
    let mut mangas = Vec::new();
    for element in document.select(&selector) {
        let link = element
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
        let title = element
            .select(&title_selector)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
        let thumbnail = element
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "data-src"));
        mangas.push(SManga {
            title: Some(title),
            url: strip_base(&abs_url(base, link, "href")),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    let next_selector = parse_selector(".pagination-list.right .to-next:not(.disabled) a")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.comic-title")?;
    let title = document
        .select(&title_selector)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
    let author_selector = parse_selector(".comic-main-right .author-list .author")?;
    let author: Vec<String> = document
        .select(&author_selector)
        .map(|element| {
            let raw = text(element);
            AUTHOR_ROLE_RE
                .as_ref()
                .map_or_else(|| raw.clone(), |regex| regex.replace(&raw, "").into_owned())
        })
        .collect();
    let description_selector = parse_selector(".comic-description-text")?;
    let description = document
        .select(&description_selector)
        .next()
        .and_then(text_or_none);
    let genre_selector = parse_selector(".comic-main-right .tag-list .tag")?;
    let genre: Vec<String> = document.select(&genre_selector).map(text).collect();
    let thumbnail_selector = parse_selector(".comic-main-thum-wrapper img")?;
    let thumbnail = document
        .select(&thumbnail_selector)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        title: Some(title),
        author: Some(author.join(", ")),
        description,
        genre: Some(genre.join(", ")),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector(".book-product-list-item")?;
    let title_selector = parse_selector(".title")?;
    let coin_selector = parse_selector(".coin")?;
    let date_selector = parse_selector(".update-date")?;
    let mut chapters = Vec::new();
    for element in document.select(&selector) {
        let title = element
            .select(&title_selector)
            .next()
            .map(text)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
        let name = if element.select(&coin_selector).next().is_some() {
            format!("🔒 {title}")
        } else {
            title
        };
        let uploaded = element.select(&date_selector).next().and_then(text_or_none);
        chapters.push(SChapter {
            url: element.attr("data-id").unwrap_or_default().to_owned(),
            name,
            date_upload: parse_tokyo_date(uploaded.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn next_page(document: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(".pagination-list.right .to-next:not(.disabled) a")?;
    Ok(document
        .select(&selector)
        .next()
        .map(|link| abs_url(base, link, "href"))
        .filter(|url| !url.is_empty()))
}

#[async_trait]
impl Source for ComicBoost {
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
        let (document, base) = self.get(format!("{BASE_URL}/genre/?p={page}")).await?;
        to_mangas_page(&document, &base)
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
        let (document, base) = self
            .get(format!(
                "{BASE_URL}/search?k={}&p={page}",
                encode_component(query)
            ))
            .await?;
        to_mangas_page(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut details, mut chapter_list, mut next) = {
            let (document, base) = self.get(format!("{BASE_URL}{}", manga.url)).await?;
            let details = parse_details(&document, &base)?;
            if !fetch_chapters {
                let mut details = details;
                details.initialized = true;
                return Ok(MangaUpdate {
                    manga: details,
                    chapters,
                    related: None,
                });
            }
            (
                details,
                parse_chapters(&document)?,
                next_page(&document, &base)?,
            )
        };
        details.initialized = true;
        while let Some(url) = next {
            let (document, base) = self.get(url).await?;
            chapter_list.extend(parse_chapters(&document)?);
            next = next_page(&document, &base)?;
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/product/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (_, viewer) = self
            .get(format!("{BASE_URL}/product/{}", chapter.url))
            .await?;
        let cid = viewer
            .query_pairs()
            .find(|(key, _)| key == "cid")
            .map(|(_, value)| value.into_owned())
            .ok_or_else(|| {
                SourceError::Other(
                    "Log in via WebView and purchase this chapter to read.".to_owned(),
                )
            })?;
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/pageapi/viewer/c.php?cid={}",
                encode_component(&cid)
            )))
            .await?
            .success()?;
        let content: Value = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let content_url = content
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?
            .to_owned();
        self.fetch_pages(content_url).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_collapses_ascii_whitespace_but_keeps_ideographic_spaces() {
        let document = Html::parse_document(
            "<h4 class=\"title\">  グラスハート\u{3000}アグリースワン\n  </h4>",
        );
        let selector = parse_selector(".title").unwrap();
        let element = document.select(&selector).next().unwrap();
        assert_eq!(text(element), "グラスハート\u{3000}アグリースワン");
    }

    #[test]
    fn encode_component_percent_encodes_query_reserved_characters() {
        assert_eq!(encode_component("love"), "love");
        assert_eq!(encode_component("a/b+c="), "a%2Fb%2Bc%3D");
    }

    #[test]
    fn chapter_dates_are_midnight_in_tokyo() {
        let date = parse_tokyo_date(Some("2026/12/04"));
        assert_eq!(date, 1_796_310_000_000);
        assert_eq!(parse_tokyo_date(None), 0);
        assert_eq!(parse_tokyo_date(Some("04/12/2026")), 0);
    }

    #[test]
    fn author_roles_are_stripped_from_the_credit() {
        let html = r#"
            <h1 class="comic-title">Title</h1>
            <div class="comic-main-right">
              <ul class="author-list">
                <li class="author"><a href="/a">原作：カエルDX</a></li>
                <li class="author"><a href="/b">漫画：ほげ</a></li>
              </ul>
            </div>
        "#;
        let document = Html::parse_document(html);
        let base = Url::parse(BASE_URL).unwrap();
        let details = parse_details(&document, &base).unwrap();
        assert_eq!(details.author.as_deref(), Some("カエルDX, ほげ"));
    }
}
