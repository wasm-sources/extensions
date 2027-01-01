mod dto;
mod markdown;
mod query;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::VecDeque;
use std::fmt::Display;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex as AsyncMutex, mpsc::Sender};
use url::Url;

use crate::dto::{Chapter, ChapterId, Genre, READ_PATH, ReadRequest, Reader, Work};
use crate::query::{API_HOST, LATEST, MEDIA_PATH, PAGE_SIZE, POPULAR};

const BASE: &str = "https://www.nexusmangas.com";
const SITE_HOST: &str = "nexusmangas.com";
const ANON_KEY: &str = concat!(
    "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.",
    "eyJpc3MiOiJzdXBhYmFzZSIsImlhdCI6MTc4NzgwMjAwMCwiZXhwIjo0OTQzNDc1NjAwLCJyb2xlIjoiYW5vbiJ9.",
    "Cnl8Jw2DeKe84OAkmJYfO33xlcZsw0TC2Nw_il0tpRs"
);

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct NexusMangas {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: AsyncMutex<GenreCache>,
    dispatches: Mutex<VecDeque<Instant>>,
}

#[derive(Default)]
struct GenreCache {
    genres: Option<Vec<String>>,
    fetched_at: i64,
    attempts: u8,
}

impl NexusMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 3_647_960_912_061_862_872,
                name: "Nexus Mangás".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Nexus Mangás ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
            now,
            genres: AsyncMutex::new(GenreCache::default()),
            dispatches: Mutex::new(VecDeque::with_capacity(3)),
        }
    }

    fn take_api_slot(&self) -> Result<Option<Duration>, SourceError> {
        let period = Duration::from_secs(1);
        let mut dispatches = self.dispatches.lock().map_err(other)?;
        let now = Instant::now();
        while dispatches
            .front()
            .is_some_and(|oldest| now.duration_since(*oldest) >= period)
        {
            dispatches.pop_front();
        }
        if dispatches.len() < 3 {
            dispatches.push_back(now);
            return Ok(None);
        }
        Ok(dispatches
            .front()
            .map(|oldest| period.saturating_sub(now.duration_since(*oldest))))
    }

    async fn send(&self, url: &Url, request: Request) -> Result<Response, SourceError> {
        let request = if url.host_str() == Some(API_HOST) {
            if url.path() != MEDIA_PATH && matches!(&self.net, Net::Host(_)) {
                while let Some(wait) = self.take_api_slot()? {
                    #[cfg(target_arch = "wasm32")]
                    std::thread::sleep(wait);
                    #[cfg(not(target_arch = "wasm32"))]
                    tokio::time::sleep(wait).await;
                }
            }
            request
                .header("apikey", ANON_KEY)
                .header("Authorization", format!("Bearer {ANON_KEY}"))
        } else {
            request
        };
        self.net.send(request).await
    }

    async fn get(&self, url: &str, count: bool) -> Result<Response, SourceError> {
        let parsed = Url::parse(url).map_err(other)?;
        let mut request = xhr(Request::get(url)).header("Cache-Control", "max-age=600");
        if count {
            request = request.header("Prefer", "count=exact");
        }
        self.send(&parsed, request).await?.success()
    }

    async fn works(&self, url: &str) -> Result<MangasPage, SourceError> {
        let works: Vec<Work> = json(&self.get(url, false).await?)?;
        Ok(MangasPage {
            has_next_page: usize::try_from(PAGE_SIZE) == Ok(works.len()),
            mangas: works.into_iter().map(Work::manga).collect(),
        })
    }

    async fn work(&self, slug: &str) -> Result<SManga, SourceError> {
        let works: Vec<Work> = json(&self.get(&query::detail(slug), false).await?)?;
        let mut manga = works.into_iter().next().ok_or_else(io)?.manga();
        manga.initialized = true;
        Ok(manga)
    }

    async fn chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        loop {
            let response = self
                .get(&query::chapters(slug, chapters.len()), true)
                .await?;
            let page: Vec<Chapter> = json(&response)?;
            let range = response
                .headers
                .iter()
                .rev()
                .find(|(name, _)| name.eq_ignore_ascii_case("Content-Range"))
                .map(|(_, value)| value.as_str())
                .ok_or_else(|| other("java.lang.NullPointerException: null"))?;
            let total = range
                .split_once('/')
                .map_or(range, |(_, total)| total)
                .parse::<usize>()
                .map_err(other)?;
            let empty = page.is_empty();
            for chapter in page {
                chapters.push(chapter.chapter(slug)?);
            }
            if empty || chapters.len() >= total {
                return Ok(chapters);
            }
        }
    }

    async fn chapter_id(&self, path: &str) -> Result<String, SourceError> {
        if let Some(id) = path.strip_prefix(READ_PATH) {
            return Ok(id.to_owned());
        }
        let (prefix, number) = path
            .rsplit_once('/')
            .ok_or_else(|| other("missing chapter number"))?;
        let slug = prefix.rsplit('/').next().unwrap_or_default();
        let response = self.get(&query::chapter_id(slug, number), false).await?;
        let matches: Vec<ChapterId> = json(&response)?;
        matches
            .into_iter()
            .next()
            .map(|chapter| chapter.id)
            .ok_or_else(io)
    }

    async fn reader(&self, chapter_id: &str, ensure_success: bool) -> Result<Reader, SourceError> {
        let url = query::reader();
        let parsed = Url::parse(&url).map_err(other)?;
        let body = serde_json::to_vec(&ReadRequest { chapter_id }).map_err(other)?;
        let request = xhr(Request::post(url, body))
            .header("Content-Type", "application/json; charset=utf-8")
            .header("x-nexus-client", "reader-v3");
        let request = if ensure_success {
            request.header("Cache-Control", "max-age=600")
        } else {
            request
        };
        let response = self.send(&parsed, request).await?;
        let response = if ensure_success {
            response.success()?
        } else {
            response
        };
        json(&response)
    }

    async fn genres(&self, before_refresh: bool) -> Option<Vec<String>> {
        let mut cache = self.genres.lock().await;
        let previous = cache.genres.clone();
        let now = (self.now)();
        let fresh = previous.is_some() && now.saturating_sub(cache.fetched_at) <= 259_200_000;
        if !fresh && cache.attempts < 3 {
            cache.attempts += 1;
            if let Ok(response) = self.get(&query::genres(), false).await
                && let Ok(genres) = json::<Vec<Genre>>(&response)
            {
                cache.genres = Some(genres.into_iter().map(|genre| genre.name).collect());
                cache.fetched_at = now;
                cache.attempts = 0;
            }
        }
        if before_refresh {
            previous
        } else {
            cache.genres.clone()
        }
    }

    async fn request_image(&self, url: &str) -> Result<Response, SourceError> {
        let mut parsed = Url::parse(url).map_err(other)?;
        let renewal = (parsed.host_str() != Some(API_HOST))
            .then(|| parsed.fragment())
            .flatten()
            .and_then(|fragment| {
                let fragment = percent_decode_str(fragment).decode_utf8_lossy();
                let (id, index) = fragment.split_once('/').unwrap_or((&fragment, &fragment));
                Some((id.to_owned(), index.parse::<i32>().ok()?))
            });
        parsed.set_fragment(None);
        let response = self.image_request(&parsed).await?;
        if response.code == 403
            && let Some((id, index)) = renewal
        {
            let renewed = self.reader(&id, false).await?.page_url(index)?;
            let renewed = Url::parse(&renewed).map_err(other)?;
            return self.image_request(&renewed).await;
        }
        Ok(response)
    }

    async fn image_request(&self, url: &Url) -> Result<Response, SourceError> {
        let request = Request::get(url.as_str())
            .header("Accept", "application/json")
            .header("Referer", format!("{BASE}/"))
            .header("Sec-Fetch-Mode", "no-cors")
            .header("Sec-Fetch-Dest", "image");
        self.send(url, request).await
    }
}

fn xhr(request: Request) -> Request {
    request
        .header("Accept", "application/json")
        .header("Referer", format!("{BASE}/"))
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Site", "same-site")
        .header("Origin", BASE)
}

fn json<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body).map_err(other)
}

fn other(error: impl Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn io() -> SourceError {
    SourceError::Io {
        host_unreachable: false,
    }
}

fn work_slug(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    if host.strip_prefix("www.").unwrap_or(host) != SITE_HOST {
        return None;
    }
    let mut path = url.path_segments()?;
    if percent_decode_str(path.next()?).decode_utf8_lossy() != "obra" {
        return None;
    }
    let slug = percent_decode_str(path.next()?).decode_utf8_lossy();
    (!slug.trim().is_empty()).then(|| slug.into_owned())
}

#[async_trait]
impl Source for NexusMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(query::filters(self.genres(true).await.as_deref()))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.works(&query::works(page, POPULAR, "", "", "", "", ""))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.works(&query::works(page, LATEST, "", "", "", "", ""))
            .await
    }

    async fn search(
        &self,
        page: i32,
        text: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(text)
            && matches!(url.scheme(), "http" | "https")
        {
            let mut mangas = Vec::new();
            if let Some(slug) = work_slug(&url) {
                let manga = self.work(&slug).await?;
                if !manga
                    .genre
                    .as_deref()
                    .unwrap_or_default()
                    .split(", ")
                    .any(|genre| genre == "Novel")
                {
                    mangas.push(manga);
                }
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let genres = if query::selection(changes, 4) > 0 {
            self.genres(false).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        self.works(&query::search(page, text, changes, &genres)?)
            .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(other(
                "java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)",
            ));
        }
        let slug = manga.url.clone();
        if fetch_details {
            manga = self.work(&slug).await?;
        }
        let chapters = if fetch_chapters {
            self.chapters(&slug).await?
        } else {
            chapters
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE}/obra/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = self.chapter_id(&chapter.url).await?;
        self.reader(&id, true).await?.pages(&id)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)?;
        let fetched = self.request_image(url).await?.success()?.into_fetched();
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.request_image(url).await?.success()?.into_fetched())
    }
}
