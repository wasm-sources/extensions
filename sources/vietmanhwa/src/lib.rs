mod dto;
mod filters;
mod turbo;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::{DetailsDto, GenreDto, GenresDto, ListDto, ReaderDto};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://vietmanhwa.org";
const SOURCE_ID: i64 = 242_689_715_978_074_590;
const SERIES_PATH: &str = "manhwa-18";
const LIST_ROUTE: &str = "routes/danh-sach";
const SEARCH_PATH: &str = "tim-kiem/nang-cao";
const SEARCH_ROUTE: &str = "routes/tim-kiem.nang-cao";
const SERIES_ROUTE: &str = "routes/manhwa-18.$slug";
const CHAPTER_ROUTE: &str = "routes/manhwa-18.$mangaSlug.$chapterSlug";
const GENRES_PATH: &str = "the-loai";
const GENRES_ROUTE: &str = "routes/the-loai._index";
const POPULAR_SORT: &str = "views";
const LATEST_SORT: &str = "updatedAt";

pub struct Vietmanhwa {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Vietmanhwa {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "VietManhwa".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("VietManhwa ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_route<T: DeserializeOwned>(
        &self,
        path: &str,
        route: &str,
        query: &[(&str, String)],
    ) -> Result<T, SourceError> {
        let url = data_url(path, route, query)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data = turbo::route_data(&response.body, route)?;
        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn list(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let query = [("page", page.to_string()), ("sort", sort.to_owned())];
        let list: ListDto = self.get_route(LIST_ROUTE_PATH, LIST_ROUTE, &query).await?;
        Ok(list_page(&list))
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let loaded: GenresDto = self.get_route(GENRES_PATH, GENRES_ROUTE, &[]).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(loaded.genres);
        }
        Ok(())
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

const LIST_ROUTE_PATH: &str = "danh-sach";

fn list_page(list: &ListDto) -> MangasPage {
    MangasPage {
        mangas: list.manga.iter().map(dto::MangaDto::to_smanga).collect(),
        has_next_page: list.has_next_page(),
    }
}

fn data_url(path: &str, route: &str, query: &[(&str, String)]) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
        segments.extend(format!("{path}.data").split('/'));
    }
    let mut pairs: Vec<(&str, &str)> = vec![("_routes", route)];
    pairs.extend(query.iter().map(|(key, value)| (*key, value.as_str())));
    url.query_pairs_mut().extend_pairs(pairs);
    Ok(url.into())
}

fn page_url(path: &str) -> String {
    format!("{BASE_URL}/{path}")
}

fn search_query(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    genres: Option<&[GenreDto]>,
) -> Vec<(&'static str, String)> {
    let mut params = vec![("apply", "1".to_owned())];
    if let Some(genres) = genres {
        let excluded = filters::genre_slugs(changes, genres, TriState::Exclude);
        let included = filters::genre_slugs(changes, genres, TriState::Include);
        if !excluded.is_empty() {
            params.push(("excludeGenres", excluded.join(",")));
        }
        if !included.is_empty() {
            params.push(("includeGenres", included.join(",")));
        }
    }
    params.push(("page", page.to_string()));
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        params.push(("q", trimmed.to_owned()));
    }
    params.push(("sort", filters::sort_value(changes).to_owned()));
    let status = filters::status_value(changes);
    if !status.is_empty() {
        params.push(("status", status.to_owned()));
    }
    params
}

fn urls_of(manga: Option<&SManga>, chapters: &[SChapter]) -> (Option<String>, Vec<Option<String>>) {
    let manga_url = manga.map(|manga| page_url(&format!("{SERIES_PATH}/{}", manga.url)));
    let chapter_urls = chapters
        .iter()
        .map(|chapter| Some(page_url(&format!("{SERIES_PATH}/{}", chapter.url))))
        .collect();
    (manga_url, chapter_urls)
}

#[async_trait]
impl Source for Vietmanhwa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(filters::filter_list(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(filters::filter_list(None))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, POPULAR_SORT).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, LATEST_SORT).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filter_changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres();
        let params = search_query(page, query, filter_changes, genres.as_deref());
        let list: ListDto = self.get_route(SEARCH_PATH, SEARCH_ROUTE, &params).await?;
        Ok(list_page(&list))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let path = format!("{SERIES_PATH}/{}", manga.url);
        let details: DetailsDto = self.get_route(&path, SERIES_ROUTE, &[]).await?;
        let mut detailed = details
            .manga
            .to_smanga(&manga.url, &details.genre_display_map);
        detailed.initialized = true;
        Ok(MangaUpdate {
            manga: detailed,
            chapters: details.chapter_list(&manga.url),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok(urls_of(manga, chapters))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let path = format!("{SERIES_PATH}/{}", chapter.url);
        let reader: ReaderDto = self.get_route(&path, CHAPTER_ROUTE, &[]).await?;
        Ok(reader.to_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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
