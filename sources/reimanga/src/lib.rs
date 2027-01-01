mod browse;
mod manga;
mod reader;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, Request, Response, nextjs};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::{Mutex, OnceCell};
use url::Url;

const BASE: &str = "https://reimanga.net";
const NAME: &str = "ReiManga";

pub struct ReiManga {
    info: SourceInfo,
    net: Net,
    view: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    session: Mutex<Option<Arc<reader::ReaderSession>>>,
    tags: OnceCell<browse::Tags>,
    excluded: Mutex<Vec<String>>,
}

fn error(e: impl Into<String>) -> SourceError {
    SourceError::Other(e.into())
}

fn xhr(request: Request, referer: &str) -> Request {
    request
        .header("Cookie", "showAdultContent=true")
        .header("Referer", referer)
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Site", "same-origin")
}

fn slug(url: &Url) -> Option<&str> {
    if !matches!(url.scheme(), "http" | "https") || url.host_str()? != "reimanga.net" {
        return None;
    }
    let mut parts = url.path_segments()?;
    if parts.next()? != "manga" {
        return None;
    }
    parts.next().filter(|s| !s.is_empty())
}

impl ReiManga {
    #[must_use]
    pub fn new(
        net: Net,
        view: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: 5_627_909_338_430_537_186,
                name: NAME.into(),
                lang: "en".into(),
                display_name: "ReiManga (EN)".into(),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            view,
            now: Arc::new(now),
            session: Mutex::default(),
            tags: OnceCell::new(),
            excluded: Mutex::default(),
        }
    }

    async fn get<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(xhr(Request::get(url), &format!("{BASE}/")))
            .await?
            .success()?;
        serde_json::from_slice(&response.body).map_err(|e| error(e.to_string()))
    }

    async fn rsc<T: DeserializeOwned>(
        &self,
        url: &str,
        predicate: fn(&Value) -> bool,
    ) -> Result<Option<T>, SourceError> {
        let response = self
            .net
            .send(xhr(
                Request::get(url).header("rsc", "1"),
                &format!("{BASE}/"),
            ))
            .await?
            .success()?;
        nextjs::extract_optional(
            response.header("Content-Type").unwrap_or_default(),
            &response.body,
            predicate,
        )
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let (url, range) = url
            .split_once('#')
            .map_or((url, None), |(path, range)| (path, Some(range)));
        let mut request = Request::get(url).header("Referer", format!("{BASE}/"));
        if url.starts_with(&format!("{BASE}/")) {
            request = request.header("Cookie", "showAdultContent=true");
        }
        if let Some(range) = range {
            request = request.header("Range", format!("bytes={range}"));
        }
        self.net
            .send(request)
            .await?
            .success()
            .map(Response::into_fetched)
    }
}

#[async_trait]
impl Source for ReiManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return self.browse(page - 1, "", &[], 2).await;
        }
        let data: Vec<manga::Entry> = self
            .get(format!("{BASE}/api/manga/trending?limit=100"))
            .await?;
        Ok(MangasPage {
            mangas: data.into_iter().map(manga::Entry::summary).collect(),
            has_next_page: true,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "", &[], 0).await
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
            let mangas = if let Some(path) = slug(&url) {
                vec![self.by_slug(path).await?]
            } else {
                vec![]
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.browse(page, query, filters, 0).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.filter_list().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![self.preference().await])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Multi(values)) = (position, value) {
            *self.excluded.lock().await = values;
        }
        self.preferences().await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update(manga, chapters, fetch_details, fetch_chapters)
            .await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}/manga/{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}/manga/{}", c.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|u| slug(&u).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let manga = self
            .by_slug(slug(&url).ok_or(SourceError::NotFound)?)
            .await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(&format!("{BASE}/manga/{}", chapter.url)).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.image(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}
