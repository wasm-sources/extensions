mod browse;
mod dto;
mod reader;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use dto::{Chapters, Series};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{
    Net, RateLimit, Request, Response,
    webview::{TurnstileOptions, turnstile_token},
};
use serde::de::DeserializeOwned;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Mutex;
use url::Url;

const BASE: &str = "https://webtoonlib.to";
const API: &str = "https://api.webtoonlib.to";
const NAME: &str = "WebtoonLib";
const HIDE: &str = "Hide adult series";

pub struct WebtoonLib {
    info: SourceInfo,
    net: Net,
    view: Arc<dyn WebView>,
    limit: RateLimit,
    reader_access: Mutex<()>,
    hide: AtomicBool,
    filters: Mutex<Option<Vec<browse::Options>>>,
}

fn error(e: impl std::fmt::Display) -> SourceError {
    SourceError::Other(e.to_string())
}
fn segment(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}
fn decode(s: &str) -> String {
    let input = format!("v={}", s.replace('+', "%2B").replace('&', "%26"));
    url::form_urlencoded::parse(input.as_bytes())
        .next()
        .map_or_else(String::new, |(_, v)| v.into_owned())
}
fn slug(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "https" | "http") || url.host_str() != Some("webtoonlib.to") {
        return None;
    }
    let mut path = url.path_segments()?;
    if path.next()? != "series" {
        return None;
    }
    path.next().filter(|v| !v.is_empty()).map(decode)
}

impl WebtoonLib {
    #[must_use]
    pub fn new(net: Net, view: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 2_442_596_821_296_482_388,
                name: NAME.into(),
                lang: "en".into(),
                display_name: format!("{NAME} (EN)"),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            view,
            limit: RateLimit::default(),
            reader_access: Mutex::default(),
            hide: AtomicBool::default(),
            filters: Mutex::default(),
        }
    }
    fn hide_adult(&self) -> bool {
        self.hide.load(Ordering::Relaxed)
    }
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) && request.url.starts_with("https://api.webtoonlib.to/")
        {
            self.limit.wait(2, 1);
        }
        self.net
            .send(request.header("Referer", format!("{BASE}/")))
            .await?
            .success()
    }
    async fn xhr(&self, request: Request) -> Result<Response, SourceError> {
        self.send(
            request
                .header("Origin", BASE)
                .header("Accept", "*/*")
                .header("Sec-Fetch-Mode", "cors")
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Site", "same-site"),
        )
        .await
    }
    async fn json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let r = self.xhr(Request::get(url)).await?;
        serde_json::from_slice(&r.body).map_err(error)
    }
    async fn verify(&self, key: &str, action: &str, path: &str) -> Result<(), SourceError> {
        let token = turnstile_token(
            self.view.as_ref(),
            BASE,
            key,
            TurnstileOptions {
                action: Some(action.into()),
                ..Default::default()
            },
        )
        .await?;
        let body = serde_json::to_vec(&serde_json::json!({"token":token})).map_err(error)?;
        self.xhr(
            Request::post(format!("{API}/{path}"), body)
                .header("Content-Type", "application/json; charset=utf-8"),
        )
        .await?;
        Ok(())
    }
    async fn series(&self, slug: &str) -> Result<Series, SourceError> {
        self.json(&format!("{API}/webtoons/slug/{}", segment(slug)))
            .await
    }
    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(slug) = slug(url) else {
            return Ok(None);
        };
        let mut manga = self.series(&slug).await?.manga();
        manga.initialized = true;
        Ok(Some(manga))
    }
    pub async fn related_mangas(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let items: Vec<Series> = self
            .json(&format!(
                "{API}/webtoons/slug/{}/related?limit=12",
                segment(&manga.url)
            ))
            .await?;
        Ok(items
            .into_iter()
            .filter(|s| !self.hide_adult() || !s.is_adult)
            .map(Series::manga)
            .collect())
    }
    async fn chapters(&self, slug: &str, series: &Series) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = vec![];
        let id = segment(&series.id);
        for page in 1.. {
            let batch:Chapters=self.json(&format!("{API}/chapters/webtoons/{id}/chapters/paginated?sort=numberDesc&page={page}&pageSize=100&languageCode=en")).await?;
            chapters.extend(
                batch
                    .items
                    .into_iter()
                    .map(|c| c.convert(slug, series.publisher_group.as_ref())),
            );
            if page >= batch.total_pages {
                break;
            }
        }
        Ok(chapters)
    }
}

#[async_trait]
impl Source for WebtoonLib {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "popularityAll").await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "latestChapter").await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.search_series(page, query, filters).await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        self.filter_list().await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.series(&manga.url).await?;
        let chapters = if fetch_chapters {
            self.chapters(&manga.url, &series).await?
        } else {
            chapters
        };
        let mut manga = series.manga();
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
            manga.map(|m| format!("{BASE}/series/{}", m.url)),
            chapters
                .iter()
                .map(|c| {
                    c.url
                        .split_once('/')
                        .map(|(slug, key)| format!("{BASE}/series/{slug}/chapter-{key}"))
                })
                .collect(),
        ))
    }
    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|u| slug(&u).is_some()))
    }
    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga: self.by_url(&url).await?.ok_or(SourceError::NotFound)?,
            chapter: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(&chapter.url).await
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
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("hide_adult".into()),
            title: Some(HIDE.into()),
            summary: Some("Also the default for the search filter".into()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_adult()),
            default: false,
        }])
    }
    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(hide)) = (position, value) {
            self.hide.store(hide, Ordering::Relaxed);
        }
        self.preferences().await
    }
}
