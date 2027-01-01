use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Duration, FixedOffset, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cycomi.com";
const HIDE_LOCKED_PREF: &str = "hide_locked";
const CATEGORY_LABELS: &[&str] = &[
    "月曜日",
    "火曜日",
    "水曜日",
    "木曜日",
    "金曜日",
    "土曜日",
    "日曜日",
    "他",
];
const CATEGORY_VALUES: &[&str] = &["1", "2", "3", "4", "5", "6", "0", "7"];

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct MangaResponse {
    #[serde(default)]
    titles: Vec<TitleList>,
}

#[derive(Deserialize)]
struct TitleList {
    #[serde(rename = "titleId")]
    title_id: i32,
    #[serde(rename = "titleName")]
    title_name: String,
    image: String,
}

impl TitleList {
    fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.title_id.to_string(),
            title: Some(self.title_name.clone()),
            thumbnail_url: Some(self.image.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct DetailsResponse {
    author: Option<String>,
    body: Option<String>,
    image: Option<String>,
    #[serde(rename = "titleId")]
    title_id: i32,
    #[serde(rename = "titleName")]
    title_name: String,
    #[serde(rename = "serialType")]
    serial_type: Option<String>,
}

impl DetailsResponse {
    fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.title_id.to_string(),
            title: Some(self.title_name.clone()),
            author: self.author.clone(),
            description: self.body.clone(),
            thumbnail_url: self.image.clone(),
            status: if matches!(self.serial_type.as_deref(), Some("end" | "shot")) {
                2
            } else {
                1
            },
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterListResponse {
    id: i32,
    #[serde(rename = "titleId")]
    title_id: i32,
    name: String,
    #[serde(rename = "subName")]
    sub_name: Option<String>,
    #[serde(rename = "startAt")]
    start_at: Option<i64>,
}

impl ChapterListResponse {
    fn to_s_chapter(&self, is_locked: bool) -> SChapter {
        let lock = if is_locked { "🔒 " } else { "" };
        let sub = self
            .sub_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .map_or_else(String::new, |name| format!(" - {name}"));
        let mut memo = Map::new();
        memo.insert("titleId".to_owned(), Value::from(self.title_id));
        SChapter {
            url: self.id.to_string(),
            name: format!("{lock}{}{sub}", self.name),
            date_upload: self.start_at.unwrap_or(0),
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct StatusResponse {
    id: i32,
    #[serde(rename = "isFreeCampaign")]
    is_free_campaign: Option<bool>,
    #[serde(rename = "purchaseUseCoin")]
    purchase_use_coin: Option<i32>,
    #[serde(rename = "rentalUseCoin")]
    rental_use_coin: Option<i32>,
    #[serde(rename = "rentalExpirationAt")]
    rental_expiration_at: Option<i64>,
}

impl StatusResponse {
    fn is_locked(&self) -> bool {
        self.is_free_campaign == Some(false)
            && (self.purchase_use_coin != Some(0) || self.rental_use_coin != Some(0))
            && self.rental_expiration_at.is_none()
    }
}

#[derive(Deserialize)]
struct ViewerResponse {
    #[serde(default)]
    pages: Vec<ViewerPage>,
}

#[derive(Deserialize)]
struct ViewerPage {
    image: String,
    #[serde(rename = "pageNumber")]
    page_number: i32,
}

pub struct Cycomi {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

impl Cycomi {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = if lang == "ja" {
            8_354_556_596_244_088_751
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "CyComi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("CyComi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    fn api_url() -> String {
        let host = Url::parse(BASE_URL)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_else(|| "cycomi.com".to_owned());
        format!("https://web.{host}/api")
    }

    fn is_hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|value| *value)
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("kotlinx.serialization: {error}")))
    }

    async fn mangas_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let data: Data<MangaResponse> = self.read(url).await?;
        Ok(titles_page(&data.data.titles))
    }

    async fn ranking_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let data: Data<Vec<TitleList>> = self.read(url).await?;
        Ok(titles_page(&data.data))
    }

    fn day_value(&self) -> i64 {
        let now = (self.now)();
        let jst = FixedOffset::east_opt(9 * 3600);
        let Some(jst) = jst else {
            return 0;
        };
        let Some(utc) = DateTime::<Utc>::from_timestamp_millis(now) else {
            return 0;
        };
        let shifted = utc.with_timezone(&jst) - Duration::hours(12);
        i64::from(shifted.weekday().number_from_monday() % 7)
    }

    async fn details(&self, title_id: &str) -> Result<SManga, SourceError> {
        let url = format!("{}/title/detail?titleId={title_id}", Self::api_url());
        let data: Data<DetailsResponse> = self.read(url).await?;
        Ok(data.data.to_s_manga())
    }

    async fn chapters(&self, title_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let locked = self.locked_chapters(title_id).await;
        let url = format!(
            "{}/chapter/paginatedList?titleId={title_id}&sort=2",
            Self::api_url()
        );
        let data: Data<Vec<ChapterListResponse>> = self.read(url).await?;
        let hide_locked = self.is_hide_locked();
        Ok(data
            .data
            .into_iter()
            .map(|chapter| {
                let is_locked = locked.get(&chapter.id).copied().unwrap_or(false);
                (chapter.to_s_chapter(is_locked), is_locked)
            })
            .filter(|(_, is_locked)| !hide_locked || !is_locked)
            .map(|(chapter, _)| chapter)
            .collect())
    }

    async fn locked_chapters(&self, title_id: &str) -> std::collections::HashMap<i32, bool> {
        let url = format!("{}/chapter/status/list?titleId={title_id}", Self::api_url());
        let Ok(Data { data }) = self.read::<Data<Vec<StatusResponse>>>(url).await else {
            return std::collections::HashMap::new();
        };
        data.into_iter()
            .map(|status| (status.id, status.is_locked()))
            .collect()
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide Paid Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hide_locked()),
            default: false,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn decrypt_image(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let Some(fragment) = Url::parse(url)
            .ok()
            .and_then(|url| url.fragment().map(str::to_owned))
        else {
            return Ok(response.into_fetched());
        };
        if fragment != "decrypt" {
            return Ok(response.into_fetched());
        }
        let Some(key) = Url::parse(url).ok().and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.nth(3).map(str::to_owned))
        }) else {
            return Ok(response.into_fetched());
        };
        if key.contains("end_page") {
            return Ok(response.into_fetched());
        }
        let body = rc4(key.as_bytes(), &response.body);
        Ok(Fetched {
            content_type: content_type(&response),
            body,
        })
    }
}

fn content_type(response: &Response) -> String {
    response
        .header("content-type")
        .unwrap_or("image/jpeg")
        .to_owned()
}

#[expect(
    clippy::indexing_slicing,
    reason = "Both permutation indices wrap modulo 256 in the 256-byte state"
)]
fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut state: [u8; 256] = [0; 256];
    for (index, slot) in state.iter_mut().enumerate() {
        *slot = u8::try_from(index).unwrap_or(u8::MAX);
    }
    if key.is_empty() {
        return data.to_vec();
    }
    let mut j: usize = 0;
    for i in 0..256 {
        j = (j + usize::from(state[i]) + usize::from(key[i % key.len()])) % 256;
        state.swap(i, j);
    }
    let mut i: usize = 0;
    j = 0;
    let mut out = Vec::with_capacity(data.len());
    for byte in data {
        i = (i + 1) % 256;
        j = (j + usize::from(state[i])) % 256;
        state.swap(i, j);
        let k = state[(usize::from(state[i]) + usize::from(state[j])) % 256];
        out.push(byte ^ k);
    }
    out
}

fn selected_state(filters: &[FilterChange]) -> i32 {
    filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .unwrap_or(0)
}

#[async_trait]
impl Source for Cycomi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORY_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(flag) = value
            && let Ok(mut hide) = self.hide_locked.lock()
        {
            *hide = flag;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.ranking_page(format!(
            "{}/titleRanking/title/list?categoryId=1",
            Self::api_url()
        ))
        .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page(format!(
            "{}/title/serialization/list/{}",
            Self::api_url(),
            self.day_value()
        ))
        .await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.is_empty() {
            let state = usize::try_from(selected_state(filters)).unwrap_or(0);
            let value = CATEGORY_VALUES.get(state).copied().unwrap_or("1");
            return self
                .mangas_page(format!(
                    "{}/title/serialization/list/{value}",
                    Self::api_url()
                ))
                .await;
        }
        let mut url = Url::parse(&format!("{}/search/list/1", Self::api_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("word", query);
        self.mangas_page(url.to_string()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title_id: String = url::form_urlencoded::byte_serialize(manga.url.as_bytes()).collect();
        let mut details = if fetch_details {
            self.details(&title_id).await?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.chapters(&title_id).await?
        } else {
            chapters
        };
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/viewer/chapter/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let title_id = chapter
            .memo
            .get("titleId")
            .and_then(Value::as_i64)
            .ok_or_else(null_pointer)?;
        let chapter_id = chapter
            .url
            .parse::<i64>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let body = format!("{{\"titleId\":{title_id},\"chapterId\":{chapter_id}}}");
        let response = self
            .net
            .send(
                Request::post(
                    format!("{}/chapter/page/list", Self::api_url()),
                    body.into_bytes(),
                )
                .header("Content-Type", "application/json")
                .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let data: Data<ViewerResponse> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("kotlinx.serialization: {error}")))?;
        if data.data.pages.is_empty() {
            return Err(SourceError::Other(
                "java.lang.Exception: Log in via WebView and rent or purchase this chapter to read."
                    .to_owned(),
            ));
        }
        Ok(data
            .data
            .pages
            .into_iter()
            .map(|page| Page {
                index: page.page_number,
                url: String::new(),
                image_url: Some(format!("{}#decrypt", page.image)),
                music_key: None,
            })
            .collect())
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
        let fetched = self.decrypt_image(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn titles_page(titles: &[TitleList]) -> MangasPage {
    MangasPage {
        mangas: titles.iter().map(TitleList::to_s_manga).collect(),
        has_next_page: false,
    }
}

fn null_pointer() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_rules_match_the_original_null_handling() {
        let locked = StatusResponse {
            id: 1,
            is_free_campaign: Some(false),
            purchase_use_coin: Some(10),
            rental_use_coin: None,
            rental_expiration_at: None,
        };
        assert!(locked.is_locked());
        let free = StatusResponse {
            id: 2,
            is_free_campaign: Some(true),
            purchase_use_coin: Some(10),
            rental_use_coin: Some(10),
            rental_expiration_at: None,
        };
        assert!(!free.is_locked());
        let rented = StatusResponse {
            id: 3,
            is_free_campaign: Some(false),
            purchase_use_coin: Some(10),
            rental_use_coin: None,
            rental_expiration_at: Some(1),
        };
        assert!(!rented.is_locked());
    }

    #[test]
    fn rc4_round_trips() {
        let key = b"secret-key";
        let data = b"decrypted image bytes";
        assert_eq!(rc4(key, &rc4(key, data)), data);
    }

    #[test]
    fn chapter_names_get_the_lock_and_subtitle() {
        let chapter = ChapterListResponse {
            id: 9,
            title_id: 139,
            name: "第1話".to_owned(),
            sub_name: Some("Sub".to_owned()),
            start_at: None,
        };
        let chapter = chapter.to_s_chapter(true);
        assert_eq!(chapter.name, "🔒 第1話 - Sub");
        assert_eq!(*chapter.memo.get("titleId").unwrap(), Value::from(139));
        assert_eq!(chapter.date_upload, 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
