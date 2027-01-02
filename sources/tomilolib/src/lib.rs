mod date;
mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_instant;
use crate::dto::{
    ApiResponse, ChapterData, ChapterDetail, ChaptersData, TitleData, TitlesData, resolve_image_url,
};
use crate::filters::{
    filter_list, selected_genres, selected_status, selected_type, sort_selection,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tomilo-lib.ru";
const SOURCE_ID: i64 = 7_420_534_233_267_322_527;
const PAGE_LIMIT: i32 = 30;
const CHAPTERS_PER_PAGE: i32 = 200;
const PREF_SHOW_ADULT: &str = "pref_show_adult";
const PREF_HIDE_PAID: &str = "pref_hide_paid";
const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const LOCKED_SCANLATOR: &str = "🔒 Платно";

pub struct Tomilolib {
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_adult: Mutex<bool>,
    hide_paid: Mutex<bool>,
}

impl Tomilolib {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Tomilo-lib".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Tomilo-lib ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            show_adult: Mutex::new(false),
            hide_paid: Mutex::new(false),
        }
    }

    fn is_show_adult(&self) -> bool {
        self.show_adult.lock().is_ok_and(|guard| *guard)
    }

    fn is_hide_paid(&self) -> bool {
        self.hide_paid.lock().is_ok_and(|guard| *guard)
    }

    fn api_url(path: &str) -> String {
        format!("{BASE_URL}/api/{path}")
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Accept", "application/json"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_mangas_page(&self, url: Url) -> Result<MangasPage, SourceError> {
        let parsed: ApiResponse<TitlesData> = self.get_json(url.to_string()).await?;
        let show_adult = self.is_show_adult();
        let mangas = parsed
            .data
            .titles
            .iter()
            .filter(|title| show_adult || !title.is_adult)
            .map(to_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: parsed.data.pagination.page < parsed.data.pagination.pages,
        })
    }

    async fn get_chapters(&self, title_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let hide_paid = self.is_hide_paid();
        let now = (self.now)();
        let mut collected: Vec<ChapterData> = Vec::new();
        let mut page: i32 = 1;
        loop {
            let url = Self::api_url(&format!(
                "chapters?titleId={title_id}&page={page}&limit={CHAPTERS_PER_PAGE}"
            ));
            let parsed: ApiResponse<ChaptersData> = self.get_json(url).await?;
            collected.extend(parsed.data.chapters);
            let total_pages = parsed.data.pagination.pages;
            page += 1;
            if page > total_pages {
                break;
            }
        }
        let mut published: Vec<&ChapterData> = collected
            .iter()
            .filter(|chapter| chapter.is_published)
            .collect();
        published.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        Ok(published
            .into_iter()
            .filter_map(|chapter| to_chapter(chapter, hide_paid, now))
            .collect())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![
            Preference::SwitchPreference {
                key: Some(PREF_SHOW_ADULT.to_owned()),
                title: Some("Показывать контент 18+".to_owned()),
                summary: Some("Включить тайтлы с пометкой 18+ в выдачу".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.is_show_adult()),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(PREF_HIDE_PAID.to_owned()),
                title: Some("Скрывать платные главы".to_owned()),
                summary: Some("Не показывать ещё не открытые платные главы в списке".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.is_hide_paid()),
                default: false,
            },
        ]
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

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        Some("pause" | "frozen") => ON_HIATUS,
        _ => UNKNOWN,
    }
}

fn to_manga(title: &TitleData) -> SManga {
    let main_title = title.name.trim().to_lowercase();
    let mut seen = std::collections::HashSet::new();
    SManga {
        url: format!("{}/{}", title.slug, title.id),
        title: Some(title.name.trim().to_owned()),
        artist: title.artist.clone(),
        author: title.author.clone(),
        alt_titles: title
            .alt_names
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && s.to_lowercase() != main_title && seen.insert(*s))
            .map(str::to_owned)
            .collect(),
        genres: title.genres.clone(),
        description: Some(title.description.clone()),

        status: parse_status(title.status.as_deref()),
        thumbnail_url: Some(title.thumbnail()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn format_chapter_number(number: f64) -> String {
    if number.fract() == 0.0 {
        return format!("{number:.0}");
    }
    number.to_string()
}

fn to_chapter(chapter: &ChapterData, hide_paid: bool, now_ms: i64) -> Option<SChapter> {
    let locked = chapter.is_paid && chapter.unlock_price > 0 && {
        let free_at = parse_instant(chapter.free_at.as_deref());
        free_at == 0 || free_at > now_ms
    };
    if locked && hide_paid {
        return None;
    }
    Some(SChapter {
        url: chapter.id.clone(),
        name: chapter
            .name
            .clone()
            .unwrap_or_else(|| format!("Глава {}", format_chapter_number(chapter.chapter_number))),
        date_upload: parse_instant(chapter.release_date.as_deref()),
        number: Some(ext_common::metadata::chapter_number_string(
            chapter.chapter_number,
        )),
        chapter_number: to_f32(chapter.chapter_number),

        scanlators: locked
            .then(|| LOCKED_SCANLATOR.to_owned())
            .into_iter()
            .collect(),
        memo: Map::new(),
        ..Default::default()
    })
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_f32(value: f64) -> f32 {
    value as f32
}

fn search_url(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    sort_by: &str,
    order: &str,
) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/api/titles"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("page", &page.to_string());
        pairs.append_pair("limit", &PAGE_LIMIT.to_string());
        if !query.trim().is_empty() {
            pairs.append_pair("search", query);
        }
        if let Some(kind) = selected_type(changes) {
            pairs.append_pair("type", kind);
        }
        if let Some(status) = selected_status(changes) {
            pairs.append_pair("status", status);
        }
        for genre in selected_genres(changes) {
            pairs.append_pair("genres", &genre);
        }
        pairs.append_pair("sortBy", sort_by);
        pairs.append_pair("order", order);
    }
    Ok(url)
}

#[async_trait]
impl Source for Tomilolib {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Bool(value) = value {
            match position {
                0 => {
                    if let Ok(mut guard) = self.show_adult.lock() {
                        *guard = value;
                    }
                }
                1 => {
                    if let Ok(mut guard) = self.hide_paid.lock() {
                        *guard = value;
                    }
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url =
            format!("{BASE_URL}/api/titles?sortBy=views&order=desc&page={page}&limit={PAGE_LIMIT}");
        let url = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        self.get_mangas_page(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/api/titles?sortBy=updatedAt&order=desc&page={page}&limit={PAGE_LIMIT}"
        );
        let url = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        self.get_mangas_page(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (sort_by, ascending) = sort_selection(changes);
        let order = if ascending { "asc" } else { "desc" };
        self.get_mangas_page(search_url(page, query, changes, sort_by, order)?)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title_id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let mut updated = manga.clone();

        if fetch_details {
            let url = Self::api_url(&format!("titles/{title_id}"));
            let parsed: ApiResponse<TitleData> = self.get_json(url).await?;
            updated = to_manga(&parsed.data);
            updated.initialized = true;
        }
        let updated_chapters = if fetch_chapters {
            self.get_chapters(&title_id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            let slug = manga.url.split('/').next().unwrap_or_default();
            format!("{BASE_URL}/titles/{slug}")
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::api_url(&format!("chapters/{}", chapter.url));
        let parsed: ApiResponse<ChapterDetail> = self.get_json(url).await?;
        let data = parsed.data;
        if data.pages.is_empty() {
            if data.is_paid {
                return Err(SourceError::Other(
                    "Глава платная и ещё не открыта бесплатно".to_owned(),
                ));
            }
            return Ok(Vec::new());
        }
        Ok(data
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(resolve_image_url(Some(page))),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
    fn alternate_titles_exclude_the_main_title_and_exact_duplicates() {
        let title: TitleData = serde_json::from_str(
            r#"{"_id":"42","name":"Заголовок","altNames":["заголовок","Alt","Alt","ALT"]}"#,
        )
        .unwrap();
        assert_eq!(to_manga(&title).alt_titles, ["Alt", "ALT"]);
    }

    #[test]
    fn statuses_follow_the_original_mapping() {
        assert_eq!(parse_status(Some("ongoing")), ONGOING);
        assert_eq!(parse_status(Some("completed")), COMPLETED);
        assert_eq!(parse_status(Some("pause")), ON_HIATUS);
        assert_eq!(parse_status(Some("frozen")), ON_HIATUS);
        assert_eq!(parse_status(None), UNKNOWN);
    }

    #[test]
    fn chapter_numbers_drop_the_decimal_part_when_whole() {
        assert_eq!(format_chapter_number(12.0), "12");
        assert_eq!(format_chapter_number(12.5), "12.5");
    }

    #[test]
    fn search_urls_keep_the_original_parameter_order() {
        let url = search_url(1, "love", &[], "views", "desc").unwrap();
        assert_eq!(
            url.as_str(),
            "https://tomilo-lib.ru/api/titles?page=1&limit=30&search=love&sortBy=views&order=desc"
        );
        let change = FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        };
        let url = search_url(1, "", &[change], "views", "desc").unwrap();
        assert_eq!(
            url.as_str(),
            "https://tomilo-lib.ru/api/titles?page=1&limit=30&type=manga&sortBy=views&order=desc"
        );
    }

    #[test]
    fn paid_chapters_are_dropped_only_when_hiding() {
        let chapter = ChapterData {
            id: "abc".to_owned(),
            chapter_number: 5.0,
            name: None,
            release_date: None,
            is_published: true,
            is_paid: true,
            unlock_price: 10,
            free_at: None,
        };
        assert!(to_chapter(&chapter, true, 0).is_none());
        let kept = to_chapter(&chapter, false, 0);
        assert_eq!(
            kept.as_ref()
                .and_then(|chapter| chapter.scanlators.first().map(String::as_str)),
            Some(LOCKED_SCANLATOR)
        );
    }
}
