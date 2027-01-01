mod publus;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.comicnettai.com";

pub struct ComicNettai {
    info: SourceInfo,
    net: Net,
}

impl ComicNettai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_398_057_210_066_455_013,
                name: "Comic Nettai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Comic Nettai ({})", lang.to_uppercase()),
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

    async fn page_list_from(&self, content_url: String) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(&content_url)
            .map_err(|error| SourceError::Other(format!("invalid content url: {error}")))?;
        let config_url = base
            .join("configuration_pack.json")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(Request::get(config_url.to_string()))
            .await?
            .success()?;
        let root: Value = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let decoded = match root.get("data").and_then(Value::as_str) {
            Some(data) => Some(
                publus::decode(data)
                    .map_err(|error| SourceError::Other(format!("publus: {error}")))?,
            ),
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
            let page = page_details(&config, file)?;
            let filename =
                publus::generate_filename(file, &keys, i32::try_from(page.no).unwrap_or(0));
            let image_url = base
                .join(&filename)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let fragment = Fragment {
                file,
                no: page.no,
                ns: nonzero(page.ns),
                ps: nonzero(page.ps),
                rs: nonzero(page.rs),
                bw: nonzero(page.block_width),
                bh: nonzero(page.block_height),
                cw: nonzero(page.width),
                ch: nonzero(page.height),
                k1: nonempty(keys.first()),
                k2: nonempty(keys.get(1)),
                k3: nonempty(keys.get(2)),
                s: page.dummy_width.is_none().then_some(false),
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

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let cid = chapter
            .memo
            .get("cid")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter has no cid".to_owned()))?;
        Ok(format!("{BASE_URL}/publus/viewer.html?cid={cid}"))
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

fn nonempty(keys: Option<&[i32; 32]>) -> Option<Vec<i32>> {
    keys.map(|keys| keys.to_vec())
        .filter(|keys| !keys.is_empty())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_or_none(element: ElementRef<'_>) -> Option<String> {
    let value = text(element);
    if value.is_empty() { None } else { Some(value) }
}

fn abs_url(element: ElementRef<'_>, attr: &str) -> String {
    let value = element.attr(attr).unwrap_or_default().trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    BASE_URL
        .parse::<Url>()
        .ok()
        .and_then(|base| base.join(value).ok())
        .map_or_else(String::new, Into::into)
}

fn strip_base(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn okhttp_query(value: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' => {
                let _formatted = write!(encoded, "%{byte:02X}");
            }
            _ => encoded.push(char::from(byte)),
        }
    }
    encoded
}

fn parse_tokyo_date(value: Option<&str>) -> i64 {
    let Some(text) = value else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y.%m.%d") else {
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

fn to_mangas_page(document: &Html) -> Result<MangasPage, SourceError> {
    let selector = parse_selector(".full--comic__list .full--comic__item")?;
    let mut mangas = Vec::new();
    for item in document.select(&selector) {
        let title_selector = parse_selector(".full--comic__title")?;
        let title = item
            .select(&title_selector)
            .next()
            .map_or_else(String::new, text);
        let thumbnail_selector = parse_selector("img.full--comic__thum")?;
        let thumbnail = item
            .select(&thumbnail_selector)
            .next()
            .map(|image| abs_url(image, "data-src"))
            .filter(|url| !url.is_empty());
        mangas.push(SManga {
            title: Some(title),
            url: strip_base(&abs_url(item, "href")),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    let next_selector =
        parse_selector(".pagenation__item:not(.is-hidde) .pagenation__item__link--next")?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_selector).next().is_some(),
    })
}

fn cid_of(href: &str) -> Value {
    Url::parse(href).ok().map_or(Value::Null, |url| {
        url.query_pairs()
            .find(|(key, _)| key == "cid")
            .map_or(Value::Null, |(_, value)| Value::String(value.into_owned()))
    })
}

fn path_segment(href: &str, index: usize) -> Result<String, SourceError> {
    let url = Url::parse(href)
        .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?;
    url.path_segments()
        .and_then(|mut segments| segments.nth(index))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("no path segment {index} in {href}")))
}

fn parse_details(document: &Html) -> Result<SManga, SourceError> {
    let title_selector = parse_selector(".detail--title")?;
    let title = document
        .select(&title_selector)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
    let author_selector = parse_selector(".detail__author__item")?;
    let author: Vec<String> = document.select(&author_selector).map(text).collect();
    let description_selector = parse_selector(".detail--discription")?;
    let description = document
        .select(&description_selector)
        .next()
        .and_then(text_or_none);
    let thumbnail_selector = parse_selector(".detail-catch__img")?;
    let thumbnail = document
        .select(&thumbnail_selector)
        .next()
        .map(|image| abs_url(image, "src"))
        .filter(|url| !url.is_empty());
    Ok(SManga {
        title: Some(title),
        author: Some(author.join(", ")),
        description,
        thumbnail_url: thumbnail,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters_page(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let chapter_selector = parse_selector(".detail--product__list a.detail--product__item")?;
    let thumb_selector = parse_selector(".detail--product__thum")?;
    let title_selector = parse_selector(".detail--product__item__title")?;
    let date_selector = parse_selector(".detail--product__item__sdate")?;
    let mut chapters = Vec::new();
    for item in document.select(&chapter_selector) {
        let thumbnail = item
            .select(&thumb_selector)
            .next()
            .map_or_else(String::new, |image| abs_url(image, "data-src"));
        let url = path_segment(&thumbnail, 2)?;
        let name = item
            .select(&title_selector)
            .next()
            .map_or_else(String::new, text);
        let uploaded = item.select(&date_selector).next().and_then(text_or_none);
        let mut memo = Map::new();
        memo.insert("cid".to_owned(), cid_of(&abs_url(item, "href")));
        chapters.push(SChapter {
            url,
            name,
            date_upload: parse_tokyo_date(uploaded.as_deref()),
            memo,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn next_page(document: &Html) -> Result<Option<String>, SourceError> {
    let selector =
        parse_selector(".pagenation__item:not(.is-hidde) .pagenation__item__link--next")?;
    Ok(document
        .select(&selector)
        .next()
        .map(|link| abs_url(link, "href"))
        .filter(|url| !url.is_empty()))
}

#[async_trait]
impl Source for ComicNettai {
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
        let (document, _) = self.get(format!("{BASE_URL}/series?page={page}")).await?;
        to_mangas_page(&document)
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
        let (document, _) = self
            .get(format!(
                "{BASE_URL}/search?q={}&page={page}",
                okhttp_query(query)
            ))
            .await?;
        to_mangas_page(&document)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, mut chapter_list, mut next) = {
            let (document, _) = self.get(format!("{BASE_URL}{}", manga.url)).await?;
            let details = parse_details(&document)?;
            if !fetch_chapters {
                return Ok(MangaUpdate {
                    manga: details,
                    chapters,
                    related: None,
                });
            }
            (
                details,
                parse_chapters_page(&document)?,
                next_page(&document)?,
            )
        };
        while let Some(url) = next {
            let (document, _) = self.get(url).await?;
            chapter_list.extend(parse_chapters_page(&document)?);
            next = next_page(&document)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let cid = chapter
            .memo
            .get("cid")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException".to_owned()))?;
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/viewer/c?cid={}",
                okhttp_query(cid)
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
        self.page_list_from(content_url).await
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
    fn chapter_dates_are_midnight_in_tokyo() {
        assert_eq!(parse_tokyo_date(Some("2026.12.04")), 1_796_310_000_000);
        assert_eq!(parse_tokyo_date(None), 0);
        assert_eq!(parse_tokyo_date(Some("12.04.2026")), 0);
    }

    #[test]
    fn fragments_omit_zero_and_empty_fields() {
        let fragment = Fragment {
            file: "item/x.xhtml",
            no: 0,
            ns: None,
            ps: None,
            rs: None,
            bw: None,
            bh: None,
            cw: None,
            ch: None,
            k1: None,
            k2: None,
            k3: None,
            s: None,
        };
        let json = serde_json::to_string(&fragment).unwrap();
        assert_eq!(json, r#"{"file":"item/x.xhtml","no":0}"#);
    }
}
