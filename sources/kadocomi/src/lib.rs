#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic-walker.com";
const SOURCE_ID: i64 = 8_396_089_563_187_142_394;
const PAGE_LIMIT: i32 = 30;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const IMAGE_SIZE: &str = "width:1284";
const NO_CHAPTER: &str = "このチャプターは非公開です\nChapter is not available!";
const AUTHOR_ROLES: [&str; 2] = ["原作", "著者"];
const ARTIST_ROLES: [&str; 3] = ["漫画", "作画", "著者"];
const SORTS: [(&str, &str); 2] = [("人気順", "popularity"), ("更新順", "update")];

#[derive(Deserialize)]
struct SeriesResponse {
    result: Vec<SeriesItem>,
    #[serde(default)]
    total: Option<i64>,
    #[serde(default)]
    pagination: Option<Pagination>,
}

impl SeriesResponse {
    fn has_next_page(&self, offset: i64, limit: i64) -> bool {
        offset + limit
            < self
                .total
                .or_else(|| self.pagination.as_ref().map(|page| page.total))
                .unwrap_or(0)
    }
}

#[derive(Deserialize)]
struct Pagination {
    total: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesItem {
    code: String,
    #[serde(default)]
    original_thumbnail: Option<String>,
    #[serde(default)]
    book_cover: Option<String>,
    title: String,
}

impl SeriesItem {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/detail/{}", self.code),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .book_cover
                .clone()
                .or_else(|| self.original_thumbnail.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct DetailsResponse {
    work: Work,
    #[serde(rename = "latestEpisodes")]
    latest_episodes: LatestEpisodes,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Work {
    code: String,
    #[serde(default)]
    original_thumbnail: Option<String>,
    #[serde(default)]
    book_cover: Option<String>,
    title: String,
    #[serde(default)]
    next_update_date_text: Option<String>,
    #[serde(default)]
    serialization_status: Option<String>,
    #[serde(default)]
    tags: Option<Vec<Named>>,
    #[serde(default)]
    genre: Option<Named>,
    #[serde(default)]
    sub_genre: Option<Named>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    authors: Option<Vec<Author>>,
}

impl Work {
    fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        if let Some(summary) = &self.summary {
            description.push_str(summary);
        }
        if let Some(next) = &self.next_update_date_text {
            description.push_str("\n\nNext Update: ");
            description.push_str(next);
        }
        let names = |roles: &[&str]| {
            let names: Vec<&str> = self
                .authors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|author| roles.contains(&author.role.as_str()))
                .map(|author| author.name.as_str())
                .collect();
            if names.is_empty() {
                None
            } else {
                Some(names.join(", "))
            }
        };
        let mut genres: Vec<&str> = Vec::new();
        if let Some(genre) = &self.genre {
            genres.push(&genre.name);
        }
        if let Some(genre) = &self.sub_genre {
            genres.push(&genre.name);
        }
        for tag in self.tags.as_deref().unwrap_or_default() {
            genres.push(&tag.name);
        }
        SManga {
            title: Some(self.title.clone()),
            thumbnail_url: self
                .book_cover
                .clone()
                .or_else(|| self.original_thumbnail.clone()),
            description: Some(description),
            author: names(&AUTHOR_ROLES),
            artist: names(&ARTIST_ROLES),
            genre: Some(genres.join(", ")),
            status: match self
                .serialization_status
                .as_deref()
                .map(str::to_lowercase)
                .as_deref()
            {
                Some("ongoing") => 1,
                Some("finished") => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Author {
    name: String,
    role: String,
}

#[derive(Deserialize)]
struct LatestEpisodes {
    result: Vec<Episode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    id: String,
    code: String,
    title: String,
    #[serde(default)]
    sub_title: Option<String>,
    #[serde(default)]
    update_date: Option<String>,
    internal: Internal,
    is_active: bool,
}

impl Episode {
    fn to_chapter(&self, work_code: &str) -> SChapter {
        let lock = if self.is_active { "" } else { "🔒 " };
        let chapter_name = match self.sub_title.as_deref() {
            Some(sub_title) if !sub_title.is_empty() => format!("{} - {sub_title}", self.title),
            _ => self.title.clone(),
        };
        let mut memo = Map::new();
        memo.insert("workCode".to_owned(), Value::from(work_code.to_owned()));
        memo.insert("episodeCode".to_owned(), Value::from(self.code.clone()));
        SChapter {
            url: self.id.clone(),
            name: format!("{lock}{chapter_name}"),
            chapter_number: episode_number(self.internal.episode_no),
            date_upload: self
                .update_date
                .as_deref()
                .and_then(parse_instant)
                .unwrap_or(0),
            scanlator: None,
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Internal {
    episode_no: i32,
}

#[derive(Deserialize)]
struct ViewerResponse {
    manuscripts: Vec<Manuscript>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manuscript {
    drm_hash: String,
    drm_image_url: String,
}

pub struct Kadocomi {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

impl Kadocomi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "カドコミ".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("カドコミ ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn is_hiding_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn api_url(path: &str, pairs: &[(&str, String)]) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/{path}"))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in pairs {
                query.append_pair(key, value);
            }
        }
        Ok(url.into())
    }

    async fn list(
        &self,
        path: &str,
        page: i32,
        before: &[(&str, &str)],
        after: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_LIMIT;
        let limit = PAGE_LIMIT.to_string();
        let offset = offset.to_string();
        let mut pairs: Vec<(&str, String)> = before
            .iter()
            .map(|(key, value)| (*key, (*value).to_owned()))
            .collect();
        pairs.push(("limit", limit));
        pairs.push(("offset", offset.clone()));
        pairs.extend(after.iter().map(|(key, value)| (*key, (*value).to_owned())));
        let url = Self::api_url(path, &pairs)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let series: SeriesResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page = series.has_next_page(
            offset.parse::<i64>().unwrap_or_default(),
            i64::from(PAGE_LIMIT),
        );
        Ok(MangasPage {
            mangas: series.result.iter().map(SeriesItem::to_smanga).collect(),
            has_next_page,
        })
    }

    fn work_code(manga: &SManga) -> &str {
        manga.url.rsplit('/').next().unwrap_or(&manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let meta = |key: &str| {
            chapter
                .memo
                .get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other(format!("missing chapter memo {key}")))
        };
        Ok(format!(
            "{BASE_URL}/detail/{}/episodes/{}",
            meta("workCode")?,
            meta("episodeCode")?
        ))
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Unavailable Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.is_hiding_locked()),
            default: false,
        }]
    }
}

fn sort_value(filters: &[FilterChange]) -> &'static str {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| SORTS.get(state).map(|(_, value)| *value))
        .unwrap_or(SORTS[0].1)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32"
)]
fn episode_number(number: i32) -> f32 {
    number as f32
}

fn parse_instant(date: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(date)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some(hex_digit(pair[0])? * 16 + hex_digit(pair[1])?))
        .collect()
}

fn xor(bytes: &[u8], key: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .zip(key.iter().cycle())
        .map(|(byte, mask)| byte ^ mask)
        .collect()
}

#[async_trait]
impl Source for Kadocomi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Note: Search and filters are applied together".to_owned(),
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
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
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = value;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("ranking", page, &[], &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("series/new", page, &[], &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.list(
            "search/keywords",
            page,
            &[("keywords", query)],
            &[("sortBy", sort_value(filters))],
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::manga_update_url(&manga)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let details: DetailsResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let hide_locked = self.is_hiding_locked();
        let chapters = details
            .latest_episodes
            .result
            .iter()
            .filter(|episode| !hide_locked || episode.is_active)
            .map(|episode| episode.to_chapter(&details.work.code))
            .collect();
        Ok(MangaUpdate {
            manga: details.work.to_smanga(),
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
            .map(|chapter| Ok(Some(Self::chapter_url(chapter)?)))
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::api_url(
            "contents/viewer",
            &[
                ("episodeId", chapter.url.clone()),
                ("imageSizeType", IMAGE_SIZE.to_owned()),
            ],
        )?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let viewer: ViewerResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if viewer.manuscripts.is_empty() {
            return Err(SourceError::Other(NO_CHAPTER.to_owned()));
        }
        Ok(viewer
            .manuscripts
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{}#{}", page.drm_image_url, page.drm_hash)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let key = Url::parse(&url)
            .ok()
            .and_then(|url| url.fragment().and_then(decode_hex));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let mut fetched = response.into_fetched();
        if let Some(key) = key.filter(|key| !key.is_empty()) {
            fetched.body = xor(&fetched.body, &key);
        }
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

impl Kadocomi {
    fn manga_update_url(manga: &SManga) -> Result<String, SourceError> {
        Self::api_url(
            "contents/details/work",
            &[("workCode", Self::work_code(manga).to_owned())],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_code_is_the_last_path_segment() {
        let manga = SManga {
            url: "/detail/KC_000061_S".to_owned(),
            ..SManga::default()
        };
        assert_eq!(Kadocomi::work_code(&manga), "KC_000061_S");
    }

    #[test]
    fn api_urls_encode_the_query() {
        assert_eq!(
            Kadocomi::api_url(
                "contents/viewer",
                &[
                    ("episodeId", "01a23a35".to_owned()),
                    ("imageSizeType", IMAGE_SIZE.to_owned()),
                ],
            )
            .unwrap_or_default(),
            "https://comic-walker.com/api/contents/viewer?episodeId=01a23a35&imageSizeType=width%3A1284"
        );
    }

    #[test]
    fn sort_states_pick_the_request_value() {
        let popularity = FilterChange {
            position: 1,
            select_state: Some(0),
            ..FilterChange::default()
        };
        let update = FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[]), "popularity");
        assert_eq!(sort_value(&[popularity]), "popularity");
        assert_eq!(sort_value(&[update]), "update");
    }

    #[test]
    fn chapters_keep_the_lock_and_the_sub_title() {
        let episode = Episode {
            id: "id".to_owned(),
            code: "code".to_owned(),
            title: "第62話".to_owned(),
            sub_title: Some("前編".to_owned()),
            update_date: Some("2026-12-06T02:00:00Z".to_owned()),
            internal: Internal { episode_no: 125 },
            is_active: false,
        };
        let chapter = episode.to_chapter("KC_000061_S");
        assert_eq!(chapter.name, "🔒 第62話 - 前編");
        assert_eq!(chapter.url, "id");
        assert_eq!(chapter.date_upload, 1_796_522_400_000);
        assert_eq!(chapter.chapter_number, 125.0);
        assert_eq!(
            chapter.memo.get("episodeCode").and_then(Value::as_str),
            Some("code")
        );
    }

    #[test]
    fn hex_keys_are_decoded_and_xored() {
        assert_eq!(decode_hex("1f17"), Some(vec![0x1f, 0x17]));
        assert_eq!(decode_hex("abc"), None);
        assert_eq!(
            xor(&[0x01, 0x02, 0x03], &[0x01, 0x02]),
            vec![0x00, 0x00, 0x02]
        );
    }
}
