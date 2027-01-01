mod dto;
mod filters;
mod html;
mod ticket;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChaptersResponse, Directory};
use crate::filters::{Browse, LATEST_SORT, POPULAR_SORT, filter_list};
use crate::html::{absolute, base_url};
use crate::ticket::{TicketRequest, TicketResponse, solve};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lectorhub.j5z.xyz";
const SOURCE_ID: i64 = 8_103_409_233_756_077_332;
const CHAPTERS_PER_REQUEST: usize = 30;

pub struct Jeazscans {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<String>>>,
    chapter_rate: RateLimit,
    reader_rate: RateLimit,
}

impl Jeazscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Jeaz Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Jeaz Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(None),
            chapter_rate: RateLimit::default(),
            reader_rate: RateLimit::default(),
        }
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<String>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(response.text())
    }

    async fn directory(&self, browse: &Browse, page: i32) -> Result<MangasPage, SourceError> {
        let url = directory_url(browse, page)?;
        let body = self.get_text(url).await?;
        let base = base_url(BASE_URL)?;
        let Directory {
            mangas,
            has_next_page,
            genres,
        } = dto::directory(&scraper::Html::parse_document(&body), &base)?;
        self.store_genres(genres);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn chapter_page(
        &self,
        manga_id: &str,
        offset: usize,
    ) -> Result<ChaptersResponse, SourceError> {
        self.chapter_rate.wait(25, 40);
        let url = chapters_url(manga_id, offset)?;
        let body = self.get_text(url).await?;
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn chapter_list(&self, manga_id: &str, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let now = (self.now)();
        let mut chapters = Vec::new();
        let mut offset = 0;
        loop {
            let page = self.chapter_page(manga_id, offset).await?;
            let fetched = page.chapters.len();
            chapters.extend(
                page.chapters
                    .iter()
                    .filter(|item| !item.is_locked)
                    .map(|item| dto::chapter(slug, item, now)),
            );
            offset += fetched;
            if !page.has_more || fetched == 0 {
                return Ok(chapters);
            }
        }
    }

    async fn ticketed_images(
        &self,
        base: &Url,
        mut images: Vec<String>,
        ticket: &ticket::ReaderTicket,
    ) -> Result<Vec<String>, SourceError> {
        let counter = solve(&ticket.nonce, ticket.bits)
            .ok_or_else(|| SourceError::Other("reader ticket has no solution".to_owned()))?;
        let request = TicketRequest {
            chapter: ticket.chapter,
            nonce: ticket.nonce.clone(),
            counter,
        };
        let body =
            serde_json::to_vec(&request).map_err(|error| SourceError::Other(error.to_string()))?;
        let ticket_url = absolute(base, &ticket.url)
            .ok_or_else(|| SourceError::Other("invalid reader ticket url".to_owned()))?;
        let response = self
            .net
            .send(Request::post(ticket_url, body))
            .await?
            .success()?;
        let parsed: TicketResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        for page in parsed.pages {
            let slot = usize::try_from(page.index)
                .ok()
                .and_then(|index| images.get_mut(index));
            if let (Some(slot), Some(url)) = (slot, absolute(base, &page.url)) {
                *slot = url;
            }
        }
        Ok(images)
    }
}

fn parse_manga_page(
    url: &str,
    body: &str,
    base: &Url,
) -> Result<(SManga, String, String), SourceError> {
    let document = scraper::Html::parse_document(body);
    let details = dto::details(url, &document, base)?;
    let manga_id = dto::manga_id(&document)?;
    let slug = base
        .path_segments()
        .and_then(|mut segments| segments.next_back().map(str::to_owned))
        .ok_or_else(|| SourceError::Other("manga page url has no slug".to_owned()))?;
    Ok((details, manga_id, slug))
}

fn directory_url(browse: &Browse, page: i32) -> Result<String, SourceError> {
    let mut url = base_url(BASE_URL)?
        .join("/directorio.php")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut().extend_pairs(browse.query_pairs(page));
    Ok(url.as_str().replace('+', "%20"))
}

fn chapters_url(manga_id: &str, offset: usize) -> Result<String, SourceError> {
    let mut url = base_url(BASE_URL)?
        .join("/api_capitulos_manga.php")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("manga_id", manga_id)
        .append_pair("offset", &offset.to_string())
        .append_pair("limit", &CHAPTERS_PER_REQUEST.to_string())
        .append_pair("orden", "desc");
    Ok(url.to_string())
}

#[async_trait]
impl Source for Jeazscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(self.cached_genres().as_deref()))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.directory(&Browse::sorted_by(POPULAR_SORT), page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.directory(&Browse::sorted_by(LATEST_SORT), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let browse = Browse::from_changes(query, filters, self.cached_genres().as_deref());
        self.directory(&browse, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let base = base_url(&response.url)?;
        let (mut details, manga_id, slug) = parse_manga_page(&manga.url, &response.text(), &base)?;
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.chapter_list(&manga_id, &slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_link = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_link, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.reader_rate.wait(20, 100);
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = base_url(&response.url)?;
        let reader = dto::reader(&response.text(), &base)?;
        let images = match reader.ticket {
            Some(ticket) => self.ticketed_images(&base, reader.images, &ticket).await?,
            None => reader.images,
        };
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
