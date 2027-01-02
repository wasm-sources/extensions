#[cfg(target_arch = "wasm32")]
mod wasm;

mod crypto;
mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterContentDto, ChapterListDto, DataDto, GenreDto, MangaDetailsDto, MangaListDto, RankingDto,
};
use crate::filters::{apply_filters, build_filters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mojoin.com";
const API_URL: &str = "https://mojoin-api.com/comics";
const SOURCE_ID: i64 = 7_068_694_966_751_037_926;

pub struct Mojoin {
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    visitor_id: String,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl Mojoin {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "MOJOIN".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: "MOJOIN (ZH)".to_owned(),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        let visitor_id = format_uuid(clock());
        Self {
            info,
            net,
            _clock: clock,
            visitor_id,
            genres: Mutex::new(None),
        }
    }

    fn request(&self, url: impl Into<String>) -> Request {
        Request {
            method: "GET".to_owned(),
            url: url.into(),
            headers: vec![
                ("device".to_owned(), "web".to_owned()),
                ("uuid".to_owned(), self.visitor_id.clone()),
            ],
            body: None,
        }
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn preload_genres(&self) -> Result<(), SourceError> {
        let response = self
            .net
            .send(self.request(format!("{API_URL}/book/type?type=1")))
            .await?
            .success()?;
        let data: DataDto<Vec<GenreDto>> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let pairs: Vec<(String, String)> = data
            .data
            .into_iter()
            .map(|genre| (genre.name, genre.id.to_string()))
            .collect();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(pairs);
        }
        Ok(())
    }

    async fn get_manga_list(
        &self,
        page: i32,
        route: &str,
        params: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/{route}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("page", &page.to_string());
            query.append_pair("rows_per_page", "30");
            for (key, value) in params {
                query.append_pair(key, value);
            }
        }
        let response = self
            .net
            .send(self.request(url.to_string()))
            .await?
            .success()?;
        let dto: DataDto<MangaListDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.data.into_mangas_page(page))
    }

    async fn fetch_details(&self, id: &str) -> Result<SManga, SourceError> {
        let response = self
            .net
            .send(self.request(format!("{API_URL}/book/info/{id}")))
            .await?
            .success()?;
        let dto: DataDto<MangaDetailsDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.data.into_smanga(id))
    }

    async fn fetch_chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(self.request(format!(
                "{API_URL}/book/{id}/chapter?page=1&rows_per_page=9999"
            )))
            .await?
            .success()?;
        let dto: DataDto<ChapterListDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.data.into_schapters(id))
    }
}

fn format_uuid(seed: i64) -> String {
    let b = seed.to_be_bytes();
    let a = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let mid = u16::from_be_bytes([b[4], b[5]]);
    let ver = (u16::from_be_bytes([b[6], b[7]]) & 0x0fff) | 0x4000;
    let var = (u16::from_be_bytes([b[0], b[1]]) & 0x3fff) | 0x8000;
    let node = u64::from_be_bytes([0, 0, b[2], b[3], b[4], b[5], b[6], b[7]]);
    format!("{a:08x}-{mid:04x}-{ver:04x}-{var:04x}-{node:012x}")
}

fn comic_id(chapter: &SChapter) -> Result<&str, SourceError> {
    chapter
        .memo
        .get("comic")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| SourceError::Other("missing comic id".to_owned()))
}

fn comic_id_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if host != "mojoin.com" && !host.ends_with(".mojoin.com") {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
    if segments.first().copied() != Some("comics") {
        return None;
    }
    let id = segments.get(1).copied()?;
    id.parse::<i32>().ok()?;
    Some(id.to_owned())
}

#[async_trait]
impl Source for Mojoin {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_genres();
        if cached.is_none() {
            let _preloaded = self.preload_genres().await;
        }
        Ok(build_filters(cached.as_deref()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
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
        let response = self
            .net
            .send(self.request(format!("{API_URL}/rank")))
            .await?
            .success()?;
        let dto: DataDto<RankingDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.data.into_mangas_page())
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(page, "book", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            let params = vec![
                ("keyword".to_owned(), trimmed.to_owned()),
                ("subtype".to_owned(), "1".to_owned()),
            ];
            return self.get_manga_list(page, "search/page", &params).await;
        }
        let cached = self.cached_genres();
        let params = apply_filters(filters, cached.as_deref());
        self.get_manga_list(page, "book", &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.clone();
        let updated_manga = if details {
            self.fetch_details(&id).await?
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            self.fetch_chapters(&id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/comics/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let id = comic_id(chapter)?;
                Ok(Some(format!("{BASE_URL}/comics/{id}/{}", chapter.url)))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = comic_id(chapter)?;
        let response = self
            .net
            .send(self.request(format!("{API_URL}/book/{id}/chapter/{}", chapter.url)))
            .await?
            .success()?;
        let dto: ChapterContentDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        dto.into_pages()
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw = self.image_url(page).await?;
        let (request_url, fragment) = match raw.split_once('#') {
            Some((url, frag)) => (url, Some(frag)),
            None => (raw.as_str(), None),
        };
        let response = self.net.send(self.request(request_url)).await?.success()?;
        let fetched = match fragment {
            Some(key) if !key.is_empty() => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: crypto::decrypt_image(key, &response.body)?,
            },
            _ => response.into_fetched(),
        };
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.request(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_music(&self, page: &Page) -> Result<Fetched, SourceError> {
        let url = page
            .music_key
            .as_deref()
            .filter(|u| !u.is_empty())
            .ok_or(SourceError::NotFound)?;
        Ok(self
            .net
            .send(self.request(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(comic_id_from_url(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Some(id) = comic_id_from_url(url) else {
            return Err(SourceError::NotFound);
        };
        let manga = self.fetch_details(&id).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
