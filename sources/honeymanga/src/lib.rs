mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    CatalogResponse, ChapterItem, ChapterResponse, CompleteManga, Frame, ResponseData,
    SearchRequestBody, SearchSort,
};
use crate::filters::{GENRES, HIDDEN_TYPES, SearchState};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://honey-manga.com.ua";
const SOURCE_ID: i64 = 4_712_783_922_379_490_416;
const IMAGE_URL: &str = "https://hmvolumestorage.b-cdn.net/public-resources";
const PAGE_SIZE: i32 = 30;
const CHAPTERS_PAGE_SIZE: i32 = 1000;
const DEFAULT_TYPE_BLOCK: &str = "Новела";
const PREF_GENRES: &str = "pref_genres_exclude";
const PREF_TYPES: &str = "pref_types_exclude";
const PREF_CONTENT: &str = "pref_content_type";
const PREF_HIDE_LOCKED: &str = "hide_locked_chapters";

struct Prefs {
    blocked_genres: Vec<String>,
    blocked_types: Vec<String>,
    content: String,
    hide_locked: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            blocked_genres: Vec::new(),
            blocked_types: vec![DEFAULT_TYPE_BLOCK.to_owned()],
            content: "all".to_owned(),
            hide_locked: true,
        }
    }
}

pub struct Honeymanga {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    prefs: Mutex<Prefs>,
}

impl Honeymanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HoneyManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("HoneyManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn data_api() -> String {
        "https://data.api.honey-manga.com.ua".to_owned()
    }

    fn search_api() -> String {
        "https://search.api.honey-manga.com.ua/v2/manga/pattern".to_owned()
    }

    fn with_prefs<T>(&self, f: impl FnOnce(&Prefs) -> T) -> T {
        match self.prefs.lock() {
            Ok(prefs) => f(&prefs),
            Err(poisoned) => f(&poisoned.into_inner()),
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid response: {error}")))
    }

    async fn catalog(
        &self,
        page: i32,
        sort_by: &str,
        request_filters: Option<Vec<dto::SearchFilter>>,
    ) -> Result<MangasPage, SourceError> {
        let body = SearchRequestBody {
            page,
            page_size: PAGE_SIZE,
            sort: SearchSort {
                sort_by: sort_by.to_owned(),
                sort_order: "DESC".to_owned(),
            },
            filters: request_filters.filter(|filters| !filters.is_empty()),
        };
        let payload = serde_json::to_vec(&body)
            .map_err(|error| SourceError::Other(format!("invalid request: {error}")))?;
        let response = self
            .net
            .send(
                Request::post(
                    format!("{}/v2/manga/cursor-list", Self::data_api()),
                    payload,
                )
                .header("Content-Type", "application/json"),
            )
            .await?
            .success()?;
        let catalog: CatalogResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid catalog: {error}")))?;
        let (blocked_types, blocked_genres, content) = self.with_prefs(|prefs| {
            (
                prefs.blocked_types.clone(),
                prefs.blocked_genres.clone(),
                prefs.content.clone(),
            )
        });
        Ok(MangasPage {
            mangas: catalog
                .data
                .iter()
                .filter_map(|item| to_smanga(item, &blocked_types, &blocked_genres, &content))
                .collect(),
            has_next_page: catalog.has_next_page(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state: SearchState = self.with_prefs(|prefs| {
            filters::search_state(changes, &prefs.blocked_genres, &prefs.blocked_types)
        });
        let mut body = SearchRequestBody {
            page,
            page_size: PAGE_SIZE,
            sort: SearchSort {
                sort_by: state.sort_by,
                sort_order: state.sort_order,
            },
            filters: Some(state.filters).filter(|filters| !filters.is_empty()),
        };
        body.page = page;
        let payload = serde_json::to_vec(&body)
            .map_err(|error| SourceError::Other(format!("invalid request: {error}")))?;
        let response = self
            .net
            .send(
                Request::post(
                    format!("{}/v2/manga/cursor-list", Self::data_api()),
                    payload,
                )
                .header("Content-Type", "application/json"),
            )
            .await?
            .success()?;
        let catalog: CatalogResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid catalog: {error}")))?;
        let (blocked_types, blocked_genres, content) = self.with_prefs(|prefs| {
            (
                prefs.blocked_types.clone(),
                prefs.blocked_genres.clone(),
                prefs.content.clone(),
            )
        });
        let mangas = catalog
            .data
            .iter()
            .filter_map(|item| to_smanga(item, &blocked_types, &blocked_genres, &content))
            .collect();
        let _ = query;
        Ok(MangasPage {
            mangas,
            has_next_page: catalog.has_next_page(),
        })
    }

    async fn search_by_name(&self, query: &str) -> Result<MangasPage, SourceError> {
        if query.chars().count() < 3 {
            return Err(SourceError::Other(
                "Запит має містити щонайменше 3 символи / The query must contain at least 3 characters"
                    .to_owned(),
            ));
        }
        let clean: String = query
            .chars()
            .filter(|ch| ch.is_alphabetic() || ch.is_numeric() || ch.is_whitespace())
            .collect();
        let url = format!("{}?query={}", Self::search_api(), encode_component(&clean));
        let results: Vec<ResponseData> = self.get_json(url).await?;
        let (blocked_types, blocked_genres, content) = self.with_prefs(|prefs| {
            (
                prefs.blocked_types.clone(),
                prefs.blocked_genres.clone(),
                prefs.content.clone(),
            )
        });
        Ok(MangasPage {
            mangas: results
                .iter()
                .filter_map(|item| to_smanga(item, &blocked_types, &blocked_genres, &content))
                .collect(),
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        if manga.url.contains("/book/") {
            manga.url.clone()
        } else {
            format!("{BASE_URL}/book/{}", manga.url)
        }
    }

    fn manga_id(manga: &SManga) -> String {
        if manga.url.contains("/book/") {
            manga.url.rsplit('/').next().unwrap_or_default().to_owned()
        } else {
            manga.url.clone()
        }
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        if chapter.url.contains("/read/") {
            return Ok(chapter.url.clone());
        }
        let manga_id = chapter
            .memo
            .get("mangaId")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing manga id in memo".to_owned()))?;
        Ok(format!("{BASE_URL}/read/{}/{manga_id}", chapter.url))
    }
}

fn encode_component(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn to_smanga(
    item: &ResponseData,
    blocked_types: &[String],
    blocked_genres: &[String],
    content_shown: &str,
) -> Option<SManga> {
    if blocked_types.iter().any(|blocked| blocked == &item.kind) {
        return None;
    }
    let genres = item.genres.as_deref().unwrap_or_default();
    if genres
        .iter()
        .any(|genre| blocked_genres.iter().any(|blocked| blocked == genre))
    {
        return None;
    }
    if content_shown == "IN" && item.adult != "18+" {
        return None;
    }
    if content_shown == "NOT_IN" && item.adult == "18+" {
        return None;
    }
    if item.title.contains("Наша команда покидає Honey Manga") {
        return None;
    }
    Some(SManga {
        url: item.id.clone(),
        title: Some(item.title.clone()),
        thumbnail_url: Some(format!("{IMAGE_URL}/{}", item.poster_id)),
        ..SManga::default()
    })
}

fn complete_to_smanga(manga: &CompleteManga) -> SManga {
    let mut genres: Vec<String> = Vec::new();
    if manga.adult.as_deref() == Some("18+") {
        genres.push("18+".to_owned());
    }
    genres.push(manga.kind.clone());
    genres.extend(manga.genres_and_tags.clone().unwrap_or_default());
    SManga {
        url: manga.id.clone(),
        title: Some(manga.title.clone()),
        thumbnail_url: Some(format!("{IMAGE_URL}/{}", manga.poster_id)),
        description: manga.description.clone(),
        genres: genres.clone(),
        rating: manga.rate.and_then(|score| {
            ext_common::metadata::rating_from_scale(
                score,
                10.0,
                manga.votenums.as_ref().and_then(|value| {
                    value
                        .as_str()
                        .and_then(|s| s.parse().ok())
                        .or_else(|| value.as_i64().and_then(|n| i32::try_from(n).ok()))
                }),
            )
        }),
        stats: ext_common::api::MangaStats {
            views: manga.views.as_deref().and_then(|n| n.parse().ok()),
            likes: manga.likes.as_deref().and_then(|n| n.parse().ok()),
            followers: manga.bookmarked.as_deref().and_then(|n| n.parse().ok()),
        },
        alt_titles: manga
            .alternative_title
            .iter()
            .flat_map(|s| s.split('/'))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        extra_info: [("Статус перекладу", manga.translation_status.clone())]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect(),
        genre: Some(genres.join(", ")),
        artist: manga.artists.as_ref().map(|items| items.join(", ")),
        author: manga.authors.as_ref().map(|items| items.join(", ")),
        status: status_of(manga.title_status.as_deref()),
        initialized: true,
        ..SManga::default()
    }
}

fn status_of(status: Option<&str>) -> i32 {
    match status.unwrap_or_default() {
        "Онґоїнґ" => 1,
        "Завершено" => 2,
        "Покинуто" => 7,
        "Призупинено" => 6,
        _ => 0,
    }
}

fn chapter_name(item: &ChapterItem) -> String {
    let suffix = if item.sub_chapter_num == 0 {
        String::new()
    } else {
        format!(".{}", item.sub_chapter_num)
    };
    let invalid = matches!(item.title.as_str(), "" | "-" | "--" | "title" | "Title");
    let title_check = if invalid || item.title.to_lowercase().contains("розділ") {
        String::new()
    } else {
        format!(" {}", item.title)
    };
    format!(
        "Том {} - Розділ {}{suffix}{title_check}",
        item.volume, item.chapter_num
    )
}

fn to_schapter(item: &ChapterItem, hide_locked: bool) -> Option<SChapter> {
    if hide_locked && item.is_monetized {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are small; SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = if item.sub_chapter_num == 0 {
        item.chapter_num as f32
    } else {
        item.chapter_num as f32 + (item.sub_chapter_num as f32 / 10.0)
    };
    let mut memo = serde_json::Map::new();
    memo.insert(
        "locked".to_owned(),
        serde_json::Value::Bool(item.is_monetized),
    );
    memo.insert(
        "mangaId".to_owned(),
        serde_json::Value::from(item.manga_id.clone()),
    );
    Some(SChapter {
        url: item.id.clone(),
        name: chapter_name(item),
        number: Some(ext_common::metadata::chapter_number_string(
            f64::from(item.chapter_num) + f64::from(item.sub_chapter_num) / 10.0,
        )),
        volume: Some(item.volume.to_string()),
        content_access: if item.is_monetized {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        stats: ext_common::api::ChapterStats {
            views: item.views,
            likes: item.likes,
        },
        chapter_number: number,
        date_upload: item
            .last_updated
            .as_deref()
            .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
            .map_or(0, |date| date.timestamp_millis()),
        memo,
        ..SChapter::default()
    })
}

fn to_page(frame: &Frame) -> Page {
    let path = frame
        .data_url
        .strip_prefix("public-resources")
        .unwrap_or(&frame.data_url);
    Page {
        index: frame.frame_index,
        url: String::new(),
        image_url: Some(format!("{IMAGE_URL}{path}")),
        music_key: None,
    }
}

#[async_trait]
impl Source for Honeymanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.with_prefs(|prefs| filters::build(&prefs.blocked_genres, &prefs.blocked_types)))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.with_prefs(preference_list))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Multi(values)) => prefs.blocked_genres = values,
                (1, PrefValue::Multi(values)) => prefs.blocked_types = values,
                (2, PrefValue::Text(text)) => prefs.content = text,
                (3, PrefValue::Bool(hide)) => prefs.hide_locked = hide,
                _ => {}
            }
        }
        Ok(self.with_prefs(preference_list))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let request_filters = self.with_prefs(|prefs| {
            filters::preference_filters(&prefs.blocked_genres, &prefs.blocked_types, &prefs.content)
        });
        self.catalog(page, "likes", Some(request_filters)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let request_filters = self.with_prefs(|prefs| {
            filters::preference_filters(&prefs.blocked_genres, &prefs.blocked_types, &prefs.content)
        });
        self.catalog(page, "lastUpdated", Some(request_filters))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            return self.search_by_name(query).await;
        }
        self.search(page, query, changes).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = Self::manga_id(&manga);
        let details = if fetch_details {
            let data: CompleteManga = self
                .get_json(format!("{}/manga/{manga_id}", Self::data_api()))
                .await?;
            complete_to_smanga(&data)
        } else {
            manga
        };
        let hide_locked = self.with_prefs(|prefs| prefs.hide_locked);
        let chapters = if fetch_chapters {
            let mut fetched = Vec::new();
            let mut page = 1;
            loop {
                let data: ChapterResponse = self
                    .get_json(format!(
                        "{}/v3/comics/{manga_id}/chapters?sortOrder=DESC&page={page}&pageSize={CHAPTERS_PAGE_SIZE}",
                        Self::data_api()
                    ))
                    .await?;
                let total = data.total;
                fetched.extend(
                    data.data
                        .iter()
                        .filter_map(|item| to_schapter(item, hide_locked)),
                );
                let total_pages = ((total + CHAPTERS_PAGE_SIZE - 1) / CHAPTERS_PAGE_SIZE).max(2);
                if total <= CHAPTERS_PAGE_SIZE || page >= total_pages {
                    break;
                }
                page += 1;
            }
            fetched
        } else {
            chapters
        };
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Self::chapter_url(chapter).map(Some))
                .collect::<Result<Vec<_>, _>>()?,
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let hide_locked = self.with_prefs(|prefs| prefs.hide_locked);
        if !hide_locked
            && chapter
                .memo
                .get("locked")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        {
            return Err(SourceError::Other("Розділ лише для меценатів.".to_owned()));
        }
        let chapter_id = if chapter.url.contains("/read/") {
            let without_last = chapter.url.rsplit_once('/').map_or("", |(rest, _)| rest);
            without_last.rsplit('/').next().unwrap_or_default()
        } else {
            chapter.url.as_str()
        };
        let frames: Vec<Frame> = self
            .get_json(format!(
                "{}/v3/chapters/{chapter_id}/frames",
                Self::data_api()
            ))
            .await?;
        Ok(frames.iter().map(to_page).collect())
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

fn preference_list(prefs: &Prefs) -> Vec<Preference> {
    let genre_entries: Vec<String> = GENRES.iter().map(|genre| (*genre).to_owned()).collect();
    let type_entries: Vec<String> = HIDDEN_TYPES.iter().map(|kind| (*kind).to_owned()).collect();
    vec![
        Preference::MultiSelectListPreference {
            key: Some(PREF_GENRES.to_owned()),
            title: Some("Приховані жанри".to_owned()),
            summary: Some(prefs.blocked_genres.join(", ")),
            visible: true,
            enabled: true,
            current_value: Some(prefs.blocked_genres.clone()),
            default: Some(Vec::new()),
            dialog_title: Some("Виберіть жанри які потрібно сховати".to_owned()),
            dialog_message: None,
            entries: genre_entries.clone(),
            entry_values: genre_entries,
        },
        Preference::MultiSelectListPreference {
            key: Some(PREF_TYPES.to_owned()),
            title: Some("Приховані категорії".to_owned()),
            summary: Some(prefs.blocked_types.join(", ")),
            visible: true,
            enabled: true,
            current_value: Some(prefs.blocked_types.clone()),
            default: Some(vec![DEFAULT_TYPE_BLOCK.to_owned()]),
            dialog_title: Some("Виберіть категорії які потрібно сховати".to_owned()),
            dialog_message: None,
            entries: type_entries.clone(),
            entry_values: type_entries,
        },
        Preference::ListPreference {
            key: Some(PREF_CONTENT.to_owned()),
            title: Some("Виберіть тип контенту для відображення".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(prefs.content.clone()),
            default: Some("all".to_owned()),
            entries: crate::filters::CONTENT_TYPES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: crate::filters::CONTENT_TYPES
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        },
        Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED.to_owned()),
            title: Some("Приховувати платні розділи".to_owned()),
            summary: Some(
                "Може викликати помилки при оновленні. Будуть відмічені іконкою: 🔒".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(prefs.hide_locked),
            default: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_chapters_with_volume_number_and_optional_title() {
        let item: ChapterItem = serde_json::from_value(json!({
            "id": "c1",
            "volume": 1,
            "chapterNum": 228,
            "subChapterNum": 0,
            "title": "Розділ 228",
            "mangaId": "m1",
            "lastUpdated": "2026-11-19T21:36:58.752Z",
            "isMonetized": false,
        }))
        .expect("chapter");
        let built = to_schapter(&item, true).expect("chapter");
        assert_eq!(built.name, "Том 1 - Розділ 228");
        assert_eq!(built.url, "c1");
        assert_eq!(built.date_upload, 1_795_124_218_752);
        assert_eq!(built.memo.get("locked"), Some(&json!(false)));

        let locked: ChapterItem = serde_json::from_value(json!({
            "id": "c2",
            "volume": 1,
            "chapterNum": 12,
            "subChapterNum": 3,
            "title": "Extra",
            "mangaId": "m1",
            "isMonetized": true,
        }))
        .expect("chapter");
        assert!(to_schapter(&locked, true).is_none());
        let shown = to_schapter(&locked, false).expect("chapter");
        assert_eq!(shown.name, "Том 1 - Розділ 12.3 Extra");
        assert!((shown.chapter_number - 12.3).abs() < f32::EPSILON);
    }

    #[test]
    fn converts_frames_to_image_urls() {
        let frame: Frame = serde_json::from_value(json!({
            "frameIndex": 0,
            "dataUrl": "public-resources/chapter/05b1/0/v1-8e94",
        }))
        .expect("frame");
        let page = to_page(&frame);
        assert_eq!(page.index, 0);
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://hmvolumestorage.b-cdn.net/public-resources/chapter/05b1/0/v1-8e94")
        );
    }

    #[test]
    fn hides_blocked_types_genres_and_mature_titles() {
        let item: ResponseData = serde_json::from_value(json!({
            "id": "x1",
            "posterId": "p1",
            "title": "T",
            "type": "Новела",
            "genres": ["Драма"],
            "adult": "18+",
        }))
        .expect("item");
        assert!(to_smanga(&item, &["Новела".to_owned()], &[], "all").is_none());
        assert!(to_smanga(&item, &[], &["Драма".to_owned()], "all").is_none());
        assert!(to_smanga(&item, &[], &[], "NOT_IN").is_none());
        assert!(to_smanga(&item, &[], &[], "all").is_some());
    }

    #[test]
    fn maps_the_status_titles() {
        assert_eq!(status_of(Some("Онґоїнґ")), 1);
        assert_eq!(status_of(Some("Завершено")), 2);
        assert_eq!(status_of(Some("Покинуто")), 7);
        assert_eq!(status_of(Some("Призупинено")), 6);
        assert_eq!(status_of(None), 0);
    }
}
