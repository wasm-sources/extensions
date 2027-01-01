mod date;
mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_instant;
use crate::dto::{
    ChapterPayload, LatestResponse, MangaData, MangaDetailResponse, RankingResponse,
    SeriesListResponse, SeriesResponse,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://olympusxyz.com";

fn resolve_cover(cover: Option<&str>) -> Option<String> {
    let raw = cover?;
    if raw.starts_with('/') {
        Some(format!("{BASE_URL}{raw}"))
    } else {
        Some(raw.to_owned())
    }
}

const SOURCE_ID: i64 = 1_596_411_039_134_168_890;
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const FILTER_FETCH_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const CACHE_TTL_MS: i64 = 60 * 60 * 1000;
const PAGE_SIZE: i32 = 20;
const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

pub struct OlympusScanlation {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    series: Mutex<Option<(i64, Arc<Vec<MangaData>>)>>,
    slugs: Mutex<HashMap<i32, String>>,
}

impl OlympusScanlation {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Olympus Scanlation".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Olympus Scanlation ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(BASE_URL.to_owned()),
            series: Mutex::new(None),
            slugs: Mutex::new(HashMap::new()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn cached_series(&self) -> Option<Arc<Vec<MangaData>>> {
        let now = (self.now)();
        let guard = self.series.lock().ok()?;
        let (stamp, series) = guard.as_ref()?;
        let result = (now - stamp < CACHE_TTL_MS).then(|| Arc::clone(series));
        drop(guard);
        result
    }

    async fn fetch_series_list(&self) -> Result<Arc<Vec<MangaData>>, SourceError> {
        if let Some(cached) = self.cached_series() {
            return Ok(cached);
        }
        let url = format!("{}/api/series/list", self.base_url());
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: SeriesListResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let comics: Vec<MangaData> = parsed
            .data
            .into_iter()
            .filter(MangaData::is_comic)
            .collect();
        let series = Arc::new(comics);
        if let Ok(mut slugs) = self.slugs.lock() {
            for manga in series.iter() {
                slugs.insert(manga.id, manga.slug.clone());
            }
        }
        if let Ok(mut guard) = self.series.lock() {
            *guard = Some(((self.now)(), Arc::clone(&series)));
        }
        Ok(series)
    }

    fn cached_slug(&self, manga_id: i32) -> Option<String> {
        self.slugs
            .lock()
            .ok()
            .and_then(|guard| guard.get(&manga_id).cloned())
    }

    async fn slug_for(&self, manga_id: i32) -> Result<String, SourceError> {
        if let Some(slug) = self.cached_slug(manga_id) {
            return Ok(slug);
        }
        self.fetch_series_list().await?;
        self.cached_slug(manga_id)
            .ok_or_else(|| SourceError::Other(format!("missing slug for {manga_id}")))
    }

    fn remember_slugs<'a>(&self, items: impl Iterator<Item = &'a MangaData>) {
        if let Ok(mut slugs) = self.slugs.lock() {
            for manga in items {
                slugs.insert(manga.id, manga.slug.clone());
            }
        }
    }

    async fn fetch_chapter_page(
        &self,
        manga_slug: &str,
        page: i32,
    ) -> Result<ChapterPayload, SourceError> {
        let url = format!(
            "{}/api/series/{manga_slug}/chapters?page={page}&direction=desc&type=comic",
            self.base_url()
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_chapter_list(
        &self,
        manga_slug: &str,
        manga_id: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let first = self.fetch_chapter_page(manga_slug, 1).await?;
        let total = first.meta.total;
        let mut chapters = first.data;
        let mut page = 2;
        while total > chapters.len() {
            let next = self.fetch_chapter_page(manga_slug, page).await?;
            chapters.extend(next.data);
            page += 1;
        }
        Ok(chapters
            .iter()
            .map(|chapter| SChapter {
                url: format!("{manga_id}/{}", chapter.id),
                name: format!("Capitulo {}", chapter.name),
                date_upload: parse_instant(chapter.published_at.as_deref()),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            })
            .collect())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let base = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some("URL base personalizada".to_owned()),
            summary: Some(base.clone()),
            visible: true,
            enabled: true,
            current_value: Some(base),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some("URL base personalizada".to_owned()),
            dialog_message: Some("Dejar en blanco para usar la predeterminada".to_owned()),
            text: None,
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

    async fn series_url(&self, manga_url: &str) -> Result<String, SourceError> {
        let manga_id = parse_id(manga_url)?;
        let slug = self.slug_for(manga_id).await?;
        Ok(format!("{}/series/comic-{slug}", self.base_url()))
    }

    async fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let (manga_id, chapter_id) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other(format!("invalid chapter url: {}", chapter.url)))?;
        let slug = self.slug_for(parse_id(manga_id)?).await?;
        Ok(format!(
            "{}/capitulo/{chapter_id}/comic-{slug}",
            self.base_url()
        ))
    }
}

fn parse_id(raw: &str) -> Result<i32, SourceError> {
    raw.parse::<i32>()
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn to_manga(manga: &MangaData) -> SManga {
    SManga {
        url: manga.id.to_string(),
        title: Some(manga.name.clone()),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: UNKNOWN,
        thumbnail_url: resolve_cover(manga.cover.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn to_latest_manga(manga: &crate::dto::LatestManga) -> SManga {
    SManga {
        url: manga.id.to_string(),
        title: Some(manga.name.clone()),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: UNKNOWN,
        thumbnail_url: resolve_cover(manga.cover.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn status_of(manga: &MangaData) -> i32 {
    match manga.status.as_ref().map(|status| status.id) {
        Some(1) => ONGOING,
        Some(3) => ON_HIATUS,
        Some(4) => COMPLETED,
        Some(5) => CANCELLED,
        _ => UNKNOWN,
    }
}

fn to_manga_details(manga: &MangaData) -> SManga {
    let mut details = to_manga(manga);
    details.description.clone_from(&manga.summary);
    details.status = status_of(manga);
    details.genre = manga.genre_names();
    details.initialized = true;
    details
}

#[async_trait]
impl Source for OlympusScanlation {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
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
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url.lock()
        {
            let trimmed = text.trim();
            *guard = if trimmed.is_empty() {
                BASE_URL.to_owned()
            } else {
                trimmed.trim_end_matches('/').to_owned()
            };
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_series_list().await?;
        let url = format!(
            "{}/api/rankings?page={page}&period=total_ranking",
            self.base_url()
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: RankingResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.remember_slugs(parsed.data.iter());
        Ok(MangasPage {
            mangas: parsed
                .data
                .iter()
                .filter(|manga| manga.is_comic())
                .map(to_manga)
                .collect(),
            has_next_page: parsed.has_next_page(),
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_series_list().await?;
        let url = format!("{}/api/new-chapters?page={page}", self.base_url());
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: LatestResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: parsed
                .data
                .iter()
                .filter(|manga| manga.is_comic())
                .map(to_latest_manga)
                .collect(),
            has_next_page: parsed.has_next_page(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let series = self.fetch_series_list().await?;
        if !query.is_empty() {
            let needle = query.to_lowercase();
            let filtered: Vec<&MangaData> = series
                .iter()
                .filter(|manga| manga.name.to_lowercase().contains(&needle))
                .collect();
            let skip = usize::try_from((page - 1) * PAGE_SIZE).unwrap_or(0);
            let take = usize::try_from(PAGE_SIZE).unwrap_or(0);
            let slice: Vec<&MangaData> = filtered.iter().skip(skip).take(take).copied().collect();
            let has_next_page =
                page * PAGE_SIZE < i32::try_from(filtered.len()).unwrap_or(i32::MAX);
            return Ok(MangasPage {
                mangas: slice.into_iter().map(to_manga).collect(),
                has_next_page,
            });
        }
        let url = format!("{}/api/series?page={page}&type=comic", self.base_url());
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: SeriesResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let page_data = parsed.data.series;
        Ok(MangasPage {
            mangas: page_data.data.iter().map(to_manga).collect(),
            has_next_page: page_data.has_next_page(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_series_list().await?;
        let manga_id = parse_id(&manga.url)?;
        let slug = self.slug_for(manga_id).await?;
        let mut updated = manga.clone();
        updated.initialized = true;
        if fetch_details {
            let url = format!("{}/api/series/{slug}?type=comic", self.base_url());
            let response = self.net.send(Request::get(url)).await?.success()?;
            let parsed: MangaDetailResponse = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            updated = to_manga_details(&parsed.data);
        }
        let updated_chapters = if fetch_chapters {
            self.fetch_chapter_list(&slug, &manga_id.to_string())
                .await?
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
        let manga_url = match manga {
            Some(manga) => Some(self.series_url(&manga.url).await?),
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(self.chapter_url(chapter).await?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.chapter_url(chapter).await?;
        let response = self.net.send(Request::get(url.clone())).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let selector = scraper::Selector::parse("main.strip div.panel > img")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    base.join(img.attr("src").unwrap_or_default())
                        .map_or_default(Into::into),
                ),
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
    fn status_ids_map_to_the_original_codes() {
        let manga = |id: i32| MangaData {
            id: 1,
            name: String::new(),
            slug: String::new(),
            cover: None,
            kind: Some("comic".to_owned()),
            summary: None,
            status: Some(crate::dto::StatusData { id }),
            genres: None,
        };
        assert_eq!(status_of(&manga(1)), ONGOING);
        assert_eq!(status_of(&manga(3)), ON_HIATUS);
        assert_eq!(status_of(&manga(4)), COMPLETED);
        assert_eq!(status_of(&manga(5)), CANCELLED);
        assert_eq!(status_of(&manga(7)), UNKNOWN);
    }

    #[test]
    fn manga_ids_must_be_numeric() {
        assert_eq!(parse_id("743").unwrap(), 743);
        assert!(parse_id("/zzzz-missing").is_err());
    }
}
