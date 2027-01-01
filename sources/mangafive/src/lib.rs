mod html;
mod publus;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, has_next_page, jsoup_text, selector, text_or_none};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-5.com";
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

const SORTS: &[(&str, &str)] = &[("最新から", "desc"), ("古い順", "asc")];

const GENRES: &[(&str, &str)] = &[
    ("All", ""),
    ("オリジナル作品", "オリジナル作品"),
    ("妖怪ウォッチシリーズ", "妖怪ウォッチシリーズ"),
    ("レベルファイブ作品", "レベルファイブ作品"),
];

#[derive(Deserialize)]
struct PublusContent {
    url: Option<String>,
    cty: Option<Value>,
    #[serde(rename = "auth_info")]
    auth_info: Option<PublusAuthInfo>,
}

#[derive(Deserialize)]
struct PublusAuthInfo {
    hti: Option<String>,
    cfg: Option<i32>,
    uuid: Option<String>,
    #[serde(rename = "pfCd")]
    pf_cd: Option<String>,
    #[serde(rename = "Policy")]
    policy: Option<String>,
    #[serde(rename = "Signature")]
    signature: Option<String>,
    #[serde(rename = "Key-Pair-Id")]
    key_pair_id: Option<String>,
}

#[derive(Deserialize)]
struct ContentPackResponse {
    #[serde(rename = "effectTargetImgs")]
    effect_target_imgs: Vec<String>,
}

pub struct Mangafive {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

impl Mangafive {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Manga-5 ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 8_712_903_623_054_427_832,
                name: "Manga-5".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn is_hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hide_locked()),
            default: false,
        }]
    }

    async fn get_text(&self, url: String) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((response.text(), base))
    }

    fn parse_page(text: &str) -> Result<MangasPage, SourceError> {
        let doc = Html::parse_document(text);
        let items = selector("a.book-list-item")?;
        let titles = selector("h3.title")?;
        let thumbs = selector("img.thum")?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let mangas = doc
            .select(&items)
            .map(|item| {
                let title = item
                    .select(&titles)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
                let href = abs_url(&base, item, "href");
                let url = Url::parse(&href)
                    .ok()
                    .and_then(|parsed| {
                        parsed
                            .path_segments()
                            .and_then(|mut s| s.next_back().map(str::to_owned))
                    })
                    .unwrap_or_default();
                Ok(SManga {
                    url,
                    title: Some(jsoup_text(title)),
                    thumbnail_url: item
                        .select(&thumbs)
                        .next()
                        .map(|img| abs_url(&base, img, "data-src")),
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&doc),
        })
    }

    fn details(doc: &Html) -> Result<SManga, SourceError> {
        let detail_selector = selector(".comic-main-right-detail")?;
        let detail = doc
            .select(&detail_selector)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let title_selector = selector("h1.comic-title")?;
        let title = detail
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let title = jsoup_text(title);
        let author_selector = selector(".author-list .author")?;
        let author = detail
            .select(&author_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let description_selector = selector(".comic-discription-text")?;
        let thumb_selector = selector(".comic-main-thum-wrapper img")?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let status = if title.contains("完結") { 2 } else { 1 };
        let manga = SManga {
            title: Some(title),
            author: Some(author),
            description: doc
                .select(&description_selector)
                .next()
                .and_then(text_or_none),
            thumbnail_url: doc
                .select(&thumb_selector)
                .next()
                .map(|img| abs_url(&base, img, "src")),
            status,
            ..SManga::default()
        };
        Ok(manga)
    }

    fn chapters(docs: &[Html], hide_locked: bool) -> Result<Vec<SChapter>, SourceError> {
        let items = selector("a.book-product-list-item")?;
        let title_selector = selector("h4.title")?;
        let date_selector = selector("p.update-date")?;
        let mut chapters = Vec::new();
        for doc in docs {
            for item in doc.select(&items) {
                let locked = item
                    .attr("class")
                    .is_some_and(|classes| classes.split(' ').any(|class| class == "js-read"));
                if hide_locked && locked {
                    continue;
                }
                let title = item
                    .select(&title_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
                let title = jsoup_text(title);
                let date = item
                    .select(&date_selector)
                    .next()
                    .and_then(text_or_none)
                    .and_then(|text| text.split(' ').next().map(str::to_owned));
                chapters.push(SChapter {
                    url: item.attr("data-id").unwrap_or_default().to_owned(),
                    name: if locked {
                        format!("🔒 {title}")
                    } else {
                        title
                    },
                    date_upload: parse_date(date.as_deref()),
                    ..SChapter::default()
                });
            }
        }
        Ok(chapters)
    }

    async fn fetch_pages(
        &self,
        content_url: &str,
        auth: Option<&PublusAuthInfo>,
    ) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(content_url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let config_url = with_auth(join_segment(&base, "configuration_pack.json"), auth);
        let response = self.net.send(Request::get(config_url)).await?.success()?;
        let root: Value = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let decoded = root
            .get("data")
            .and_then(Value::as_str)
            .map(publus::decode)
            .transpose()
            .map_err(SourceError::Other)?;
        let config = if let Some(decoded) = &decoded {
            serde_json::from_str::<Value>(&decoded.json)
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
            let filename = publus::generate_filename(&entry.file, &keys, details.no);
            let image_url = with_auth(join_segments(&base, &filename), auth);
            pages.push(Page {
                index: entry.index,
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn pack_pages(
        &self,
        content_url: &str,
        auth: Option<&PublusAuthInfo>,
    ) -> Result<Vec<Page>, SourceError> {
        let base = Url::parse(content_url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let pack_url = with_auth(join_segment(&base, "content.json"), auth);
        let response = self.net.send(Request::get(pack_url)).await?.success()?;
        let packs: Vec<Vec<ContentPackResponse>> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(packs
            .into_iter()
            .flatten()
            .flat_map(|pack| pack.effect_target_imgs)
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(with_auth(join_segments(&base, &path), auth)),
                music_key: None,
            })
            .collect())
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

fn sort_index(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < SORTS.len())
        .unwrap_or_default()
}

fn genre_index(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < GENRES.len())
        .unwrap_or_default()
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y/%m/%d") else {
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

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'*') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn with_auth(url: String, auth: Option<&PublusAuthInfo>) -> String {
    let Some(auth) = auth else {
        return url;
    };
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some(value) = &auth.hti {
        params.push(("hti", value.clone()));
    }
    if let Some(value) = auth.cfg {
        params.push(("cfg", value.to_string()));
    }
    if let Some(value) = &auth.uuid {
        params.push(("uuid", value.clone()));
    }
    if let Some(value) = &auth.pf_cd {
        params.push(("pfCd", value.clone()));
    }
    if let Some(value) = &auth.policy {
        params.push(("Policy", value.clone()));
    }
    if let Some(value) = &auth.signature {
        params.push(("Signature", value.clone()));
    }
    if let Some(value) = &auth.key_pair_id {
        params.push(("Key-Pair-Id", value.clone()));
    }
    if params.is_empty() {
        return url;
    }
    let query = params
        .into_iter()
        .map(|(key, value)| format!("{key}={}", encode_query_value(&value)))
        .collect::<Vec<_>>()
        .join("&");
    if url.contains('?') {
        format!("{url}&{query}")
    } else {
        format!("{url}?{query}")
    }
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
}

#[async_trait]
impl Source for Mangafive {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genres".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (text, _) = self.get_text(format!("{BASE_URL}/ranking")).await?;
        Self::parse_page(&text)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (text, _) = self.get_text(format!("{BASE_URL}/series?p={page}")).await?;
        Self::parse_page(&text)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = SORTS
            .get(sort_index(filters))
            .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
            .1;
        let genre = GENRES
            .get(genre_index(filters))
            .ok_or_else(|| SourceError::Other("invalid GENRES index".to_owned()))?
            .1;
        let url = if query.trim().is_empty() {
            format!(
                "{BASE_URL}/genre/{}?p={page}&order={}",
                encode_path_segment(genre),
                encode_query_value(sort)
            )
        } else {
            format!(
                "{BASE_URL}/search?k={}&p={page}&order={}",
                encode_query_value(query),
                encode_query_value(sort)
            )
        };
        let (text, _) = self.get_text(url).await?;
        Self::parse_page(&text)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{BASE_URL}/content/{}", manga.url);
        let (text, _) = self.get_text(manga_url.clone()).await?;
        let mut details = Self::details(&Html::parse_document(&text))?;
        details.url = manga.url.clone();
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let hide_locked = self.is_hide_locked();
        let mut texts = vec![text];
        let mut next =
            has_next_page(&Html::parse_document(texts.first().ok_or_else(|| {
                SourceError::Other("invalid texts index".to_owned())
            })?));
        let mut page = 1;
        while next {
            page += 1;
            let (text, _) = self.get_text(format!("{manga_url}?p={page}")).await?;
            next = has_next_page(&Html::parse_document(&text));
            texts.push(text);
        }
        let docs: Vec<Html> = texts
            .iter()
            .map(|text| Html::parse_document(text))
            .collect();
        let chapters = Self::chapters(&docs, hide_locked)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/content/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/product/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let product_url = format!("{BASE_URL}/product/{}", chapter.url);
        let response = self.net.send(Request::get(product_url)).await?.success()?;
        let final_url = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let is_launcher = final_url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .is_some_and(|last| last == "ads_before_launching_viewer.html");
        let cid = if is_launcher {
            let doc = Html::parse_document(&response.text());
            let button = doc
                .select(&selector("button[onclick]")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing reader button".to_owned()))?;
            let onclick = button.attr("onclick").map_or("", str::trim);
            let url = onclick
                .split_once('\'')
                .and_then(|(_, rest)| rest.split_once('\''))
                .map_or("", |(url, _)| url);
            Url::parse(url).ok().and_then(|parsed| {
                parsed
                    .query_pairs()
                    .find(|(key, _)| key == "cid")
                    .map(|(_, value)| value.into_owned())
            })
        } else {
            final_url
                .query_pairs()
                .find(|(key, _)| key == "cid")
                .map(|(_, value)| value.into_owned())
        };
        let Some(cid) = cid else {
            return Err(SourceError::Other(
                "java.lang.Exception: Log in via WebView and purchase this product to read."
                    .to_owned(),
            ));
        };
        let license_url = format!("{BASE_URL}/api4js/contents/license?cid={cid}");
        let license: PublusContent = serde_json::from_slice(
            &self
                .net
                .send(Request::get(license_url))
                .await?
                .success()?
                .body,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let auth = license.auth_info;
        let content_url = license.url.unwrap_or_default();
        if cty_value(license.cty.as_ref()) == Some(3) {
            return Err(SourceError::Other(
                "java.lang.Exception: Novels are not supported!".to_owned(),
            ));
        }
        if cty_value(license.cty.as_ref()) == Some(6) {
            return self.pack_pages(&content_url, auth.as_ref()).await;
        }
        self.fetch_pages(&content_url, auth.as_ref()).await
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

fn cty_value(cty: Option<&Value>) -> Option<i64> {
    match cty? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

fn encode_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
mod wasm;
