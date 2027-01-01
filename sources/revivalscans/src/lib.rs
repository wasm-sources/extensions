#[cfg(target_arch = "wasm32")]
mod wasm;

mod rsc;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.revivalscans.com";
const SOURCE_ID: i64 = 6_875_037_148_225_675_112;
const PREF_SHOW_PREMIUM: &str = "pref_show_premium";
const PREF_SHOW_PREMIUM_SUMMARY: &str = "Show chapters that require a paid subscription to read. (Note: These chapters cannot be read through the extension without an active subscription.)";

const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
struct SeriesResponse {
    series: Vec<Series>,
}

#[derive(Deserialize)]
struct Series {
    id: String,
    title: String,
    #[serde(rename = "coverImage")]
    cover_image: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
struct ManhwaResponse {
    manhwa: Manhwa,
}

#[derive(Deserialize)]
struct Manhwa {
    id: String,
    title: String,
    #[serde(rename = "coverImage")]
    cover_image: Option<String>,
    description: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    genres: Option<Vec<String>>,
    status: Option<String>,
    chapters: Option<Vec<Chapter>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: String,
    number: f32,
    title: Option<String>,
    release_date: Option<String>,
    access_roles: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PagesResponse {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

pub struct Revivalscans {
    info: SourceInfo,
    net: Net,
    show_premium: Mutex<bool>,
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        Some("hiatus") => ON_HIATUS,
        _ => UNKNOWN,
    }
}

fn absolute(cover_image: Option<&String>) -> Option<String> {
    cover_image.map(|cover| format!("{BASE_URL}{cover}"))
}

fn parse_instant(text: Option<&str>) -> i64 {
    text.and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |instant| instant.timestamp_millis())
}

impl Revivalscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Revival Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Revival Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_premium: Mutex::new(false),
        }
    }

    fn is_show_premium(&self) -> bool {
        self.show_premium.lock().is_ok_and(|guard| *guard)
    }

    async fn read(&self, url: &str) -> Result<String, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("RSC", "1"))
            .await?
            .success()?
            .text())
    }

    async fn popular_page(&self) -> Result<Vec<Series>, SourceError> {
        let body = self.read(&format!("{BASE_URL}/series")).await?;
        let found = rsc::find_json(&body, &|value: &Value| value.get("series").is_some())
            .ok_or_else(|| SourceError::Other("Failed to extract popular manga".to_owned()))?;
        let dto: SeriesResponse =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.series)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_PREMIUM.to_owned()),
            title: Some("Show premium chapters".to_owned()),
            summary: Some(PREF_SHOW_PREMIUM_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_show_premium()),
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
}

fn series_to_manga(series: &Series) -> SManga {
    SManga {
        url: series.id.clone(),
        title: Some(series.title.clone()),
        thumbnail_url: absolute(series.cover_image.as_ref()),
        status: parse_status(series.status.as_deref()),
        ..SManga::default()
    }
}

fn manhwa_to_manga(manhwa: &Manhwa) -> SManga {
    SManga {
        url: manhwa.id.clone(),
        title: Some(manhwa.title.clone()),
        thumbnail_url: absolute(manhwa.cover_image.as_ref()),
        description: manhwa.description.clone(),
        author: manhwa.author.clone(),
        artist: manhwa.artist.clone(),
        genre: manhwa.genres.as_ref().map(|genres| genres.join(", ")),
        status: parse_status(manhwa.status.as_deref()),
        initialized: true,
        ..SManga::default()
    }
}

fn chapter_name(chapter: &Chapter, premium: bool) -> String {
    let name = chapter
        .title
        .clone()
        .unwrap_or_else(|| format!("Chapter {}", chapter.number));
    if premium {
        format!("🔒 {name}")
    } else {
        name
    }
}

fn to_chapters(manhwa: &Manhwa, show_premium: bool) -> Vec<SChapter> {
    let Some(chapters) = &manhwa.chapters else {
        return Vec::new();
    };
    let mut chapters: Vec<SChapter> = chapters
        .iter()
        .filter(|chapter| show_premium || !is_premium(chapter))
        .map(|chapter| SChapter {
            url: format!("/read/{}/{}", manhwa.id, chapter.id),
            name: chapter_name(chapter, is_premium(chapter)),
            chapter_number: chapter.number,
            date_upload: parse_instant(chapter.release_date.as_deref()),
            ..SChapter::default()
        })
        .collect();
    chapters.sort_by(|left, right| {
        right
            .chapter_number
            .partial_cmp(&left.chapter_number)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    chapters
}

fn is_premium(chapter: &Chapter) -> bool {
    chapter
        .access_roles
        .as_ref()
        .is_some_and(|roles| !roles.iter().any(|role| role == "reader"))
}

#[async_trait]
impl Source for Revivalscans {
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
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.show_premium.lock()
        {
            *guard = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let series = self.popular_page().await?;
        Ok(MangasPage {
            mangas: series.iter().map(series_to_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.to_lowercase();
        let mangas = self
            .popular_page()
            .await?
            .iter()
            .filter(|series| series.title.to_lowercase().contains(&query))
            .map(series_to_manga)
            .collect();
        Ok(MangasPage {
            mangas,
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
        let body = self
            .read(&format!("{BASE_URL}/series/{}", manga.url))
            .await?;
        let found = rsc::find_json(&body, &|value: &Value| value.get("manhwa").is_some())
            .ok_or_else(|| SourceError::Other("Failed to extract manga details".to_owned()))?;
        let dto: ManhwaResponse =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangaUpdate {
            manga: manhwa_to_manga(&dto.manhwa),
            chapters: to_chapters(&dto.manhwa, self.is_show_premium()),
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
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self.read(&format!("{BASE_URL}{}", chapter.url)).await?;
        let found = rsc::find_json(&body, &|value: &Value| value.get("pages").is_some())
            .ok_or_else(|| SourceError::Other("Failed to extract pages".to_owned()))?;
        let dto: PagesResponse =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if page.url.starts_with("http") {
                    page.url.clone()
                } else {
                    format!("{BASE_URL}{}", page.url)
                }),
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn statuses_map_to_manga_constants() {
        assert_eq!(parse_status(Some("Ongoing")), ONGOING);
        assert_eq!(parse_status(Some("completed")), COMPLETED);
        assert_eq!(parse_status(Some("Hiatus")), ON_HIATUS);
        assert_eq!(parse_status(None), UNKNOWN);
        assert_eq!(parse_status(Some("Cancelled")), UNKNOWN);
    }

    #[test]
    fn premium_chapters_need_the_reader_role() {
        let chapter = |roles: Option<Vec<String>>| Chapter {
            id: "1".to_owned(),
            number: 1.0,
            title: None,
            release_date: None,
            access_roles: roles,
        };
        assert!(!is_premium(&chapter(Some(vec!["reader".to_owned()]))));
        assert!(is_premium(&chapter(Some(Vec::new()))));
        assert!(!is_premium(&chapter(None)));
    }

    #[test]
    fn chapter_names_fall_back_to_the_number() {
        let chapter = Chapter {
            id: "1".to_owned(),
            number: 95.0,
            title: None,
            release_date: None,
            access_roles: None,
        };
        assert_eq!(chapter_name(&chapter, false), "Chapter 95");
        assert_eq!(chapter_name(&chapter, true), "🔒 Chapter 95");
    }

    #[test]
    fn instants_parse_iso_strings() {
        assert!(parse_instant(Some("2026-09-10T18:28:18.278Z")) > 1_700_000_000_000);
        assert_eq!(parse_instant(Some("nope")), 0);
        assert_eq!(parse_instant(None), 0);
    }
}
