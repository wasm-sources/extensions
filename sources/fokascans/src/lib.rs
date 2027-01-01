mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{EntryDto, LibraryDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://fokascans.pages.dev";
const API_URL: &str = "https://fokascans-api.themadrefoka.workers.dev/";
const SOURCE_ID: i64 = 3_533_678_542_470_353_642;

pub struct Fokascans {
    info: SourceInfo,
    net: Net,
}

impl Fokascans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "FokaScans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("FokaScans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn library(&self) -> Result<Vec<EntryDto>, SourceError> {
        let response = self.net.send(Request::get(API_URL)).await?.success()?;
        let library: LibraryDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(library
            .library
            .into_iter()
            .filter(EntryDto::is_readable)
            .collect())
    }

    async fn entry(&self, id: &str) -> Result<EntryDto, SourceError> {
        self.library()
            .await?
            .into_iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| {
                SourceError::Other(
                    "Collection contains no element matching the predicate.".to_owned(),
                )
            })
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if base_host.as_deref() != url.host_str() {
            return Ok(None);
        }
        let Some(id) = url.path_segments().and_then(|mut segments| segments.nth(1)) else {
            return Ok(None);
        };
        Ok(self
            .library()
            .await?
            .iter()
            .find(|entry| entry.id == id)
            .map(EntryDto::to_smanga))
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

#[async_trait]
impl Source for Fokascans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = self
            .library()
            .await?
            .iter()
            .map(EntryDto::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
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
        let mangas = self
            .library()
            .await?
            .iter()
            .filter(|entry| entry.matches(query))
            .map(EntryDto::to_smanga)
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
        let id = manga
            .url
            .rsplit_once('/')
            .map_or(manga.url.as_str(), |(_, id)| id);
        let entry = self.entry(id).await?;
        let mut details = entry.to_smanga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: entry.to_schapters()?,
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let path = chapter.url.strip_prefix('/').unwrap_or(&chapter.url);
        let parts: Vec<&str> = path.split('/').collect();
        let (Some(entry_id), Some(chapter_id)) = (parts.get(1).copied(), parts.get(2).copied())
        else {
            return Err(SourceError::Other("chapter url without ids".to_owned()));
        };
        let entry = self.entry(entry_id).await?;
        Ok(entry
            .pages(chapter_id)?
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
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
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
