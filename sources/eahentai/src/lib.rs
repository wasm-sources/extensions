mod album;
mod query;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use album::{Album, AlbumList, image_url, parse_date};
use query::{PAGE_SIZE, SORT_ALL_TIME, SORT_LATEST};

#[cfg(target_arch = "wasm32")]
mod wasm;

const BASE_URL: &str = "https://eahentai.com";
const API_URL: &str = "https://eahentai.com/api/image";
const REFERER: &str = "https://eahentai.com/";

pub struct EAHentai {
    net: Net,
    info: SourceInfo,
    updates_in_flight: Mutex<HashSet<String>>,
}

struct ActiveUpdate<'a> {
    keys: &'a Mutex<HashSet<String>>,
    key: &'a str,
}

impl Drop for ActiveUpdate<'_> {
    fn drop(&mut self) {
        if let Ok(mut keys) = self.keys.lock() {
            keys.remove(self.key);
        }
    }
}

impl EAHentai {
    #[must_use]
    pub fn new(_lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            updates_in_flight: Mutex::new(HashSet::new()),
            info: SourceInfo {
                id: 6_252_565_297_586_539_202,
                name: "EAHentai".into(),
                lang: "en".into(),
                supports_latest: true,
                is_configurable: false,
                display_name: "EAHentai (EN)".into(),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let request = Request::get(url)
            .header("Referer", REFERER)
            .header("Accept", "*/*")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Site", "same-origin");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_popular(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let url = query::browse_url("popular", page, Some(sort));
        let albums: Vec<Album> = self.get_json(url).await?;
        Ok(MangasPage {
            has_next_page: albums.len() == PAGE_SIZE,
            mangas: albums.into_iter().map(Album::into_manga).collect(),
        })
    }

    async fn fetch_album(&self, id: &str) -> Result<Album, SourceError> {
        let url = Url::parse(&format!("{API_URL}/album/{id}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let albums: Vec<Album> = self.get_json(url.into()).await?;
        albums.into_iter().next().ok_or_else(|| {
            SourceError::Other("java.util.NoSuchElementException: List is empty.".into())
        })
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = Request::get(url).header("Referer", REFERER);
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }

    fn begin_update<'a>(&'a self, key: &'a str) -> Result<ActiveUpdate<'a>, SourceError> {
        let mut keys = self
            .updates_in_flight
            .lock()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !keys.insert(key.to_owned()) {
            return Err(SourceError::Other(
                "java.lang.IllegalStateException: getMangaUpdate must not be called concurrently for same manga".into(),
            ));
        }
        drop(keys);
        Ok(ActiveUpdate {
            keys: &self.updates_in_flight,
            key,
        })
    }
}

#[async_trait]
impl Source for EAHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(query::filters())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_popular(page, SORT_ALL_TIME).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let albums: AlbumList = self
            .get_json(query::browse_url("latest", page, None))
            .await?;
        Ok(albums.into_mangas_page(page))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = match query::album_id(&url) {
                Some(id) => vec![self.fetch_album(&id.to_string()).await?.into_details()],
                None => Vec::new(),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }

        let sort = query::sort(filters)?;
        let query = query.trim();
        if query.is_empty() {
            return if sort == SORT_LATEST {
                self.latest(page).await
            } else {
                self.fetch_popular(page, sort).await
            };
        }
        let kind = query::search_type(filters)?;
        let albums: AlbumList = self
            .get_json(query::search_url(page, query, sort, kind))
            .await?;
        Ok(albums.into_mangas_page(page))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".into(),
            ));
        }

        let _update = self.begin_update(&manga.url)?;
        let album = self.fetch_album(&manga.url).await?;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Chapter".into(),
            date_upload: parse_date(&album.add_dt),
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: album.into_details(),
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/a/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/a/{}/0", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut images = self.fetch_album(&chapter.url).await?.images;
        images.sort_by_key(|image| image.sort);
        images
            .into_iter()
            .enumerate()
            .map(|(index, image)| {
                Ok(Page {
                    index: i32::try_from(index)
                        .map_err(|error| SourceError::Other(error.to_string()))?,
                    url: String::new(),
                    image_url: Some(image_url(&image.image_uri)),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch(url).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}
