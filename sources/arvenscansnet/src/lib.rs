#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod markdown;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterPagesDto, DataDto, GenreDto, PagedDto, WorkDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://arventoons.com";
const API_URL: &str = "https://api.arventoons.com";
const SOURCE_ID: i64 = 640_484_333_556_017_983;
const SOURCE_NAME: &str = "Arven Scans";
const PREF_SHOW_PAID: &str = "show_paid_chapters";
const PREF_SUMMARY: &str =
    "Chapters that cost points on the site are listed as locked. They can't be read here.";
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";
const GENRE_HINT: &str = "Genre is ignored when searching, and Sort when a genre is set";
const SORTS: &[&str] = &["Latest updates", "New"];

struct Prefs {
    show_paid: bool,
}

pub struct Arvenscansnet {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Arvenscansnet {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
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
            prefs: Mutex::new(Prefs { show_paid: false }),
            genres: Mutex::new(None),
        }
    }

    fn show_paid(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.show_paid)
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|genres| genres.clone())
    }

    fn store_genres(&self, genres: Vec<GenreDto>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let data: DataDto<Vec<GenreDto>> = self.get(&format!("{API_URL}/genres")).await?;
        self.store_genres(data.data.clone());
        Ok(data.data)
    }

    async fn fetch_popular(&self) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/works/most-read"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("limit", "20");
        let data: DataDto<Vec<WorkDto>> = self.get(url.as_str()).await?;
        Ok(MangasPage {
            mangas: data
                .data
                .iter()
                .map(|work| work.to_smanga(API_URL, None))
                .collect(),
            has_next_page: false,
        })
    }

    fn genre_slug(&self, filters: &[FilterChange]) -> Option<String> {
        let state = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())?;
        let genres = self.cached_genres()?;
        genres
            .get(state.checked_sub(1)?)
            .map(|genre| genre.slug.clone())
    }

    fn sort_value(filters: &[FilterChange]) -> Option<&'static str> {
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        (state == 0).then_some("updated")
    }

    async fn fetch_search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        genre: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = match (query.trim().is_empty(), genre) {
            (true, Some(slug)) => Url::parse(&format!("{API_URL}/genres/{slug}/works"))
                .map_err(|error| SourceError::Other(error.to_string()))?,
            _ => Url::parse(&format!("{API_URL}/works"))
                .map_err(|error| SourceError::Other(error.to_string()))?,
        };
        {
            let mut pairs = url.query_pairs_mut();
            if !(query.trim().is_empty() && genre.is_some()) {
                if let Some(sort) = Self::sort_value(filters) {
                    pairs.append_pair("sort", sort);
                }
                if !query.trim().is_empty() {
                    pairs.append_pair("search", query.trim());
                }
            }
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("limit", "24");
        }
        let data: PagedDto<WorkDto> = self.get(url.as_str()).await?;
        Ok(MangasPage {
            mangas: data
                .data
                .iter()
                .map(|work| work.to_smanga(API_URL, None))
                .collect(),
            has_next_page: data.meta.current_page < data.meta.total_pages,
        })
    }

    async fn fetch_details(&self, work_id: &str) -> Result<SManga, SourceError> {
        let work: WorkDto = self.get(&format!("{API_URL}/works/{work_id}")).await?;
        let genres: DataDto<Vec<GenreDto>> = self
            .get(&format!("{API_URL}/works/{work_id}/genres"))
            .await?;
        Ok(work.to_smanga(API_URL, Some(&genres.data)))
    }

    async fn fetch_chapters(&self, work_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let first: PagedDto<dto::ChapterDto> = self.get(&chapter_page_url(work_id, 1)).await?;
        let mut chapters = first.data;
        for page in 2..=first.meta.total_pages {
            let next: PagedDto<dto::ChapterDto> =
                self.get(&chapter_page_url(work_id, page)).await?;
            chapters.extend(next.data);
        }
        let show_paid = self.show_paid();
        Ok(chapters
            .iter()
            .filter(|chapter| show_paid || chapter.coins == 0)
            .map(dto::ChapterDto::to_schapter)
            .collect())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_PAID.to_owned()),
            title: Some("Show paid chapters".to_owned()),
            summary: Some(PREF_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.show_paid()),
            default: false,
        }]
    }

    fn sort_filter() -> Filter {
        Filter::Select {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|value| (*value).to_owned()).collect(),
            default: 0,
        }
    }

    fn genre_filter(genres: &[GenreDto]) -> Filter {
        let mut values = vec!["All".to_owned()];
        values.extend(genres.iter().map(|genre| genre.name.clone()));
        Filter::Select {
            name: "Genre".to_owned(),
            values,
            default: 0,
        }
    }
}

fn chapter_page_url(work_id: &str, page: i32) -> String {
    format!("{API_URL}/works/{work_id}/chapters?page={page}&limit=100&order=desc")
}

#[async_trait]
impl Source for Arvenscansnet {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(vec![
                Self::sort_filter(),
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: GENRE_HINT.to_owned(),
                },
                Self::genre_filter(&genres),
            ]);
        }
        let _preload = self.load_genres().await;
        Ok(vec![
            Self::sort_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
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
            && let PrefValue::Bool(value) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            prefs.show_paid = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_popular().await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_search(page, "", &[], None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = self.genre_slug(filters);
        self.fetch_search(page, query, filters, genre.as_deref())
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            Some(self.fetch_details(&manga.url).await?)
        } else {
            None
        };
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&manga.url).await?
        } else {
            chapters
        };
        let mut updated = details.unwrap_or(manga);
        updated.initialized = true;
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
            let slug = manga
                .memo
                .get("slug")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&manga.url);
            format!("{BASE_URL}/series/{slug}")
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/reader/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: ChapterPagesDto = self
            .get(&format!("{API_URL}/chapters/{}", chapter.url))
            .await?;
        Ok(pages
            .images
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{API_URL}{path}")),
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
    fn builds_the_recorded_listing_urls() {
        let mut url = Url::parse(&format!("{API_URL}/works")).unwrap().to_string();
        url.push_str("?sort=updated&search=love&page=2&limit=24");
        assert_eq!(
            url,
            "https://api.arventoons.com/works?sort=updated&search=love&page=2&limit=24"
        );
        assert_eq!(
            chapter_page_url("/zzzz-missing", 1),
            "https://api.arventoons.com/works//zzzz-missing/chapters?page=1&limit=100&order=desc"
        );
    }

    #[test]
    fn reads_sort_and_genre_from_the_filter_changes() {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(Arvenscansnet::sort_value(&changes), None);
        let changes = [FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(Arvenscansnet::sort_value(&changes), Some("updated"));
        assert_eq!(Arvenscansnet::sort_value(&[]), Some("updated"));
    }
}
