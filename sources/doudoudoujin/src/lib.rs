mod dto;
mod filters;
mod turbo;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use dto::{MangaPagesDto, SeriesDetailsDto, SeriesDto, SeriesListDto};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://doudoudoujin.com";
const SOURCE_ID: i64 = 4_031_568_581_018_999_460;
const DATA_SUFFIX: &str = ".data";

pub struct Doudoudoujin {
    info: SourceInfo,
    net: Net,
}

impl Doudoudoujin {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DouDouDoujin".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("DouDouDoujin ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_data<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let stream: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let data = turbo::root_data(&stream)?;
        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_series(&self, genre: Option<&str>) -> Result<Vec<SeriesDto>, SourceError> {
        let mut series = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let url = series_url(genre, cursor.as_deref())?;
            let page = self.fetch_data::<SeriesListDto>(url).await?.series;
            series.extend(page.items);
            cursor = page.next;
            if cursor.is_none() {
                return Ok(series);
            }
        }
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

fn series_url(genre: Option<&str>, cursor: Option<&str>) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
        path.push("series.data");
    }
    let pairs: Vec<(&str, &str)> = genre
        .map(|genre| ("genre", genre))
        .into_iter()
        .chain(cursor.map(|cursor| ("after", cursor)))
        .collect();
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    Ok(url.into())
}

fn data_url(path: &str) -> Result<String, SourceError> {
    Url::parse(&format!("{BASE_URL}{path}{DATA_SUFFIX}"))
        .map(String::from)
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn urls_of(manga: Option<&SManga>, chapters: &[SChapter]) -> (Option<String>, Vec<Option<String>>) {
    let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
    let chapter_urls = chapters
        .iter()
        .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
        .collect();
    (manga_url, chapter_urls)
}

#[async_trait]
impl Source for Doudoudoujin {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let series = self.search_series(None).await?;
        Ok(MangasPage {
            mangas: series.iter().map(SeriesDto::to_smanga).collect(),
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
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = filters::genre_slug(filters);
        let series = self.search_series(genre).await?;
        let needle = query.trim();
        Ok(MangasPage {
            mangas: series
                .iter()
                .filter(|series| series.matches(needle))
                .map(SeriesDto::to_smanga)
                .collect(),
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
        let details: SeriesDetailsDto = self.fetch_data(data_url(&manga.url)?).await?;
        let mut mangas = details.mangas;
        mangas.sort_by(|left, right| right.number().total_cmp(&left.number()));
        Ok(MangaUpdate {
            manga: details.series.to_smanga(),
            chapters: mangas.iter().map(dto::MangaDto::to_schapter).collect(),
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
        let data: MangaPagesDto = self.fetch_data(data_url(&chapter.url)?).await?;
        let mut pages = data.manga.pages;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url),
            })
            .collect())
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
            let _ = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
