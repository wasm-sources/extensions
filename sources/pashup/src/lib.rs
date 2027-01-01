mod dto;
mod html;
mod publus;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Content, ContentResponse, PublusContent};
use crate::publus::{Decoded, generate_filename};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://pash-up.jp";
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const PAGE_LIMIT: i32 = 10;

pub struct Pashup {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

impl Pashup {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let display_name = format!("Pash Up! ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 4_500_173_675_620_672_840,
                name: "Pash Up!".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    fn is_hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn parse_page(response: &ContentResponse, page: i32) -> MangasPage {
        let mangas = response.contents.iter().map(Content::to_smanga).collect();
        let has_next_page = response.total_results > page * PAGE_LIMIT;
        MangasPage {
            mangas,
            has_next_page,
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Paid Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hide_locked()),
            default: false,
        }]
    }

    fn chapter(product: &crate::dto::Product, series_id: &str) -> SChapter {
        let is_locked = product.is_locked();
        let mut memo = Map::new();
        memo.insert("seriesId".to_owned(), Value::String(series_id.to_owned()));
        if !is_locked {
            memo.insert(
                "viewerUrl".to_owned(),
                Value::String(product.download_url.clone()),
            );
        }
        SChapter {
            url: product.id.clone(),
            name: if is_locked {
                format!("🔒 {}", product.name)
            } else {
                product.name.clone()
            },
            date_upload: parse_date(product.start_date.as_deref()),
            memo,
            ..SChapter::default()
        }
    }

    fn manga_update(&self, response: &ContentResponse) -> Result<MangaUpdate, SourceError> {
        let hide_locked = self.is_hide_locked();
        let now = (self.now)();
        let mut episodes: Vec<(i64, SChapter)> = Vec::new();
        let mut volumes: Vec<(i64, SChapter)> = Vec::new();
        for content in &response.contents {
            let Some(product) = content.product.as_ref() else {
                continue;
            };
            if !product.is_available(now) || (hide_locked && product.is_locked()) {
                continue;
            }
            let chapter = Self::chapter(product, &content.series_id);
            let dated = (chapter.date_upload, chapter);
            match product.sales_unit.as_deref() {
                Some("2") => volumes.push(dated),
                Some("1") => episodes.push(dated),
                _ => {}
            }
        }
        episodes.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
        volumes.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
        let Some(first) = response.contents.first() else {
            return Err(SourceError::Other(
                "java.util.NoSuchElementException: List is empty.".to_owned(),
            ));
        };
        let mut manga = first.to_smanga();
        manga.initialized = true;
        let chapters = episodes
            .into_iter()
            .chain(volumes)
            .map(|(_, chapter)| chapter)
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn fetch_pages(&self, content_url: &str) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(content_url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let config_url = join_segment(&base, "configuration_pack.json");
        let root: Value = self.get_json(&config_url).await?;
        let decoded = root
            .get("data")
            .and_then(Value::as_str)
            .map(publus::decode)
            .transpose()
            .map_err(SourceError::Other)?;
        let config = if let Some(Decoded { json, .. }) = &decoded {
            serde_json::from_str::<Value>(json)
                .map_err(|error| SourceError::Other(error.to_string()))?
        } else {
            root
        };
        let keys = decoded.map_or_else(Vec::new, |decoded| decoded.keys);
        let configuration: Configuration = serde_json::from_value(
            config
                .get("configuration")
                .ok_or_else(|| SourceError::Other("configuration not found".to_owned()))?
                .clone(),
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pages = Vec::new();
        for entry in configuration.contents {
            let page_config: PageConfig = serde_json::from_value(
                config
                    .get(&entry.file)
                    .ok_or_else(|| SourceError::Other("missing page config".to_owned()))?
                    .clone(),
            )
            .map_err(|error| SourceError::Other(error.to_string()))?;
            let details = page_config
                .file_link_info
                .page_link_info_list
                .into_iter()
                .next()
                .map(|link| link.page)
                .ok_or_else(|| SourceError::Other("empty page link list".to_owned()))?;
            let filename = generate_filename(&entry.file, &keys, details.no);
            let image_url = join_segments(&base, &filename);
            let fragment = Fragment {
                file: &entry.file,
                no: details.no,
                ns: details.ns,
                ps: details.ps,
                rs: details.rs,
                bw: details.block_width,
                bh: details.block_height,
                cw: details.size.width,
                ch: details.size.height,
                k1: keys.first().map_or_else(Vec::new, |key| key.to_vec()),
                k2: keys.get(1).map_or_else(Vec::new, |key| key.to_vec()),
                k3: keys.get(2).map_or_else(Vec::new, |key| key.to_vec()),
                s: if details.dummy_width.is_some() {
                    None
                } else {
                    Some(false)
                },
            };
            let fragment = serde_json::to_string(&fragment)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index: entry.index,
                url: String::new(),
                image_url: Some(format!("{image_url}#{fragment}")),
                music_key: None,
            });
        }
        Ok(pages)
    }
}

impl Content {
    fn to_smanga(&self) -> SManga {
        let author = self.writers.as_ref().map(|writers| {
            writers
                .iter()
                .map(|writer| format!("{}: {}", writer.role_name, writer.name))
                .collect::<Vec<_>>()
                .join(", ")
        });
        let description = self.explain.as_deref().map(html::fragment_text);
        let genre = self.tags.as_ref().map(|tags| tags.join(", "));
        let status = self.tags.as_ref().map(|tags| {
            if tags.iter().any(|tag| tag.contains("完結")) {
                2
            } else {
                1
            }
        });
        let mut manga = SManga {
            url: self.series_id.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .images
                .as_ref()
                .and_then(|images| images.series.clone()),
            author,
            description,
            genre,
            ..SManga::default()
        };
        if let Some(status) = status {
            manga.status = status;
        }
        manga
    }
}

impl crate::dto::Product {
    fn is_locked(&self) -> bool {
        self.download_url.contains("/pageapi/download")
    }

    fn is_available(&self, now: i64) -> bool {
        let end = parse_date(self.end_date.as_deref());
        end == 0 || end + 86_400_000 > now
    }
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(9 * 3600) else {
        return 0;
    };
    let Some(datetime) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    offset
        .from_local_datetime(&datetime)
        .single()
        .map_or(0, |value| value.timestamp_millis())
}

#[async_trait]
impl Source for Pashup {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_LIMIT;
        let url = format!(
            "{BASE_URL}/pageapi/contents.php?type=ranking&period=daily&category=2&limit={PAGE_LIMIT}&offset={offset}"
        );
        let response: ContentResponse = self.get_json(&url).await?;
        Ok(Self::parse_page(&response, page))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_LIMIT;
        let url = format!(
            "{BASE_URL}/pageapi/products.php?type=update&period=daily&category=2&unit=2&lastest=1&limit={PAGE_LIMIT}&offset={offset}"
        );
        let response: ContentResponse = self.get_json(&url).await?;
        Ok(Self::parse_page(&response, page))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/pageapi/contents.php?type=search&reserve=1&keyword={}&limit=9999",
            query_value(query)
        );
        let response: ContentResponse = self.get_json(&url).await?;
        Ok(MangasPage {
            mangas: response
                .contents
                .iter()
                .filter(|content| content.category == "2")
                .map(Content::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!(
            "{BASE_URL}/pageapi/products.php?type=contents&id={}&limit=9999&order=nodesc",
            query_value(&manga.url)
        );
        let response: ContentResponse = self.get_json(&url).await?;
        self.manga_update(&response)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/content/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                chapter
                    .memo
                    .get("viewerUrl")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        chapter
                            .memo
                            .get("seriesId")
                            .and_then(Value::as_str)
                            .map(|series| format!("{BASE_URL}/content/{series}"))
                    })
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let viewer_url = chapter
            .memo
            .get("viewerUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                SourceError::Other(
                    "java.lang.Exception: Log in via WebView and purchase this product to read."
                        .to_owned(),
                )
            })?;
        let parsed = Url::parse(viewer_url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let cid = parsed
            .query_pairs()
            .find(|(key, _)| key == "cid")
            .map_or_else(String::new, |(_, value)| value.into_owned());
        let url = format!("{BASE_URL}/pageapi/viewer/c.php?cid={}", query_value(&cid));
        let content: PublusContent = self.get_json(&url).await?;
        let content_url = content.url.ok_or_else(|| {
            SourceError::Other("java.lang.Exception: Refresh Chapter List".to_owned())
        })?;
        self.fetch_pages(&content_url).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let image_url = url.split('#').next().unwrap_or(&url).to_owned();
        let fetched = self.fetch_to_file(&image_url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[derive(Deserialize)]
struct Configuration {
    contents: Vec<ContentEntry>,
}

#[derive(Deserialize)]
struct ContentEntry {
    index: i32,
    file: String,
}

#[derive(Deserialize)]
struct PageConfig {
    #[serde(rename = "FileLinkInfo")]
    file_link_info: FileLinkInfo,
}

#[derive(Deserialize)]
struct FileLinkInfo {
    #[serde(rename = "PageLinkInfoList")]
    page_link_info_list: Vec<PageLinkWrapper>,
}

#[derive(Deserialize)]
struct PageLinkWrapper {
    #[serde(rename = "Page")]
    page: PageDetails,
}

#[derive(Deserialize)]
struct PageDetails {
    #[serde(rename = "No", default)]
    no: i32,
    #[serde(rename = "NS", default)]
    ns: i64,
    #[serde(rename = "PS", default)]
    ps: i64,
    #[serde(rename = "RS", default)]
    rs: i64,
    #[serde(rename = "BlockWidth", default)]
    block_width: i32,
    #[serde(rename = "BlockHeight", default)]
    block_height: i32,
    #[serde(rename = "DummyWidth")]
    dummy_width: Option<i32>,
    #[serde(rename = "Size")]
    size: PageSize,
}

#[derive(Deserialize)]
struct PageSize {
    #[serde(rename = "Width")]
    width: i32,
    #[serde(rename = "Height")]
    height: i32,
}

#[derive(Serialize)]
struct Fragment<'a> {
    file: &'a str,
    no: i32,
    #[serde(skip_serializing_if = "is_zero")]
    ns: i64,
    #[serde(skip_serializing_if = "is_zero")]
    ps: i64,
    #[serde(skip_serializing_if = "is_zero")]
    rs: i64,
    #[serde(skip_serializing_if = "is_zero")]
    bw: i32,
    #[serde(skip_serializing_if = "is_zero")]
    bh: i32,
    #[serde(skip_serializing_if = "is_zero")]
    cw: i32,
    #[serde(skip_serializing_if = "is_zero")]
    ch: i32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    k1: Vec<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    k2: Vec<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    k3: Vec<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    s: Option<bool>,
}

fn is_zero<T: PartialEq + Default>(value: &T) -> bool {
    *value == T::default()
}

fn join_segment(base: &Url, segment: &str) -> String {
    let mut url = base.clone();
    if let Ok(mut segments) = url.path_segments_mut() {
        segments.pop_if_empty();
        segments.push(segment);
    }
    url.into()
}

fn join_segments(base: &Url, path: &str) -> String {
    let mut url = base.clone();
    if let Ok(mut segments) = url.path_segments_mut() {
        segments.pop_if_empty();
        for segment in path.split('/') {
            segments.push(segment);
        }
    }
    url.into()
}

fn query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'*') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokyo_dates() {
        assert_eq!(parse_date(Some("2020-09-09")), 1_599_577_200_000);
        assert_eq!(parse_date(Some("2026-06-05")), 1_780_585_200_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("not a date")), 0);
    }

    #[test]
    fn query_values_encode_like_okhttp() {
        assert_eq!(query_value("a+b/c=="), "a%2Bb%2Fc%3D%3D");
        assert_eq!(query_value("love"), "love");
    }

    #[test]
    fn paid_products_are_the_ones_with_a_download_url() {
        let product = crate::dto::Product {
            id: "1".to_owned(),
            name: "n".to_owned(),
            start_date: None,
            end_date: None,
            download_url: "https://pash-up.jp/pageapi/download?x=1".to_owned(),
            sales_unit: Some("1".to_owned()),
        };
        assert!(product.is_locked());
        assert!(product.is_available(0));
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
