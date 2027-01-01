mod date;
mod dto;
mod markdown;
mod nextjs;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{ComicDto, ComicListDto, EpisodePagesDto};

#[cfg(target_arch = "wasm32")]
mod wasm;

pub const BASE_URL: &str = "https://toon-hub.com";
const SOURCE_ID: i64 = 7_889_116_924_213_609_541;
const SOURCE_NAME: &str = "Toon Hub";
const PREF_HIDE_LOCKED: &str = "pref_hide_locked";

const GENRES: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Adventure", Some("adventure")),
    ("Business", Some("business")),
    ("Cheating", Some("cheating")),
    ("Comedy", Some("comedy")),
    ("Drama", Some("drama")),
    ("Exclusive", Some("exclusive")),
    ("Family", Some("family")),
    ("Fantasy", Some("fantasy")),
    ("Harem", Some("harem")),
    ("Historical", Some("historical")),
    ("Mystery", Some("mystery")),
    ("Psychological", Some("psychological")),
    ("Romance", Some("romance")),
    ("School Life", Some("school-life")),
    ("Sci-Fi", Some("sci-fi")),
    ("Sport", Some("sport")),
];

pub struct Toonhub {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

fn is_comic_list(value: &Value) -> bool {
    value.get("data").is_some() && value.get("totalPages").is_some()
}

fn is_comic(value: &Value) -> bool {
    value.get("episodes").is_some() && value.get("slug").is_some()
}

fn is_episode_pages(value: &Value) -> bool {
    value.get("panels").is_some()
}

fn genre_value(state: usize) -> Option<&'static str> {
    GENRES.get(state).and_then(|(_, value)| *value)
}

fn select_state(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

impl Toonhub {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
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

    fn preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED.to_owned()),
            title: Some("Hide locked episodes".to_owned()),
            summary: Some(
                "Locked episodes (🔒) need a VIP membership or coins on the site.".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.is_hiding_locked()),
            default: false,
        }]
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn extract<T: DeserializeOwned>(
        &self,
        url: String,
        predicate: fn(&Value) -> bool,
    ) -> Result<T, SourceError> {
        let document = self.get_document(url).await?;
        let Some(value) = nextjs::extract(&document, predicate) else {
            return Err(SourceError::Other(
                "No matching Next.js payload found".to_owned(),
            ));
        };
        serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_comics(&self, path: &str) -> Result<MangasPage, SourceError> {
        let list: ComicListDto = self
            .extract(format!("{BASE_URL}{path}"), is_comic_list)
            .await?;
        Ok(MangasPage {
            mangas: list.data.iter().map(ComicDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn get_comic(&self, slug: &str) -> Result<ComicDto, SourceError> {
        self.extract(format!("{BASE_URL}/comics/{slug}/"), is_comic)
            .await
    }
}

#[async_trait]
impl Source for Toonhub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Genre".to_owned(),
            values: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics("/popular/").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_comics("/new/").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let path = match genre_value(select_state(filters)) {
            Some(genre) => format!("/genres/{genre}/"),
            None => "/comics/".to_owned(),
        };
        let page = self.get_comics(&path).await?;
        let needle = query.trim().to_lowercase();
        let mangas = page
            .mangas
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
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
        let comic = self.get_comic(&manga.url).await?;
        let mut updated = comic.to_smanga();
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: comic.to_schapters(self.is_hiding_locked()),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/comics/{}/", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let document = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let Some(value) = nextjs::extract(&document, is_episode_pages) else {
            return Ok(Vec::new());
        };
        let episode: EpisodePagesDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut panels = episode.panels;
        panels.sort_by_key(|panel| panel.index);
        Ok(panels
            .iter()
            .enumerate()
            .map(|(index, panel)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(panel.url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_states_map_to_paths() {
        assert_eq!(genre_value(0), None);
        assert_eq!(genre_value(1), Some("adventure"));
        assert_eq!(genre_value(GENRES.len()), None);
        assert_eq!(GENRES.len(), 17);
    }

    #[test]
    fn filter_changes_read_the_first_select() {
        let change = |state: i32| FilterChange {
            position: 0,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(select_state(&[]), 0);
        assert_eq!(select_state(&[change(3)]), 3);
    }

    #[test]
    fn payload_predicates_match_their_dtos() {
        assert!(is_comic_list(
            &serde_json::json!({"data": [], "totalPages": 1})
        ));
        assert!(!is_comic_list(&serde_json::json!({"data": []})));
        assert!(is_comic(&serde_json::json!({"slug": "a", "episodes": []})));
        assert!(!is_comic(&serde_json::json!({"slug": "a"})));
        assert!(is_episode_pages(&serde_json::json!({"panels": []})));
    }
}
