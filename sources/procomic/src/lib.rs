mod browse;
mod dto;
mod reader;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use dto::{ChapterRef, Chapters, Content};
use ext_common::{
    Net, RateLimit, Request,
    api::{
        Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
        ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
    },
};
use serde::de::DeserializeOwned;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{Mutex, OnceCell};
use url::Url;

const BASE: &str = "https://procomic.pro";
const MIRROR: &str = "https://procomic.net";
const NAME: &str = "ProComic";
const COOKIE: &str = "safe_browsing=off";

pub struct ProComic {
    info: SourceInfo,
    net: Net,
    view: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    genres: OnceCell<Vec<browse::Genre>>,
    token: Mutex<Option<String>>,
    popular: Mutex<i32>,
    latest: Mutex<i32>,
    search: Mutex<i32>,
    show_locked: AtomicBool,
    mirror: AtomicBool,
    limit: RateLimit,
    list_limit: RateLimit,
}
fn error(e: impl Into<String>) -> SourceError {
    SourceError::Other(e.into())
}
fn site(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && matches!(url.host_str(), Some("procomic.pro" | "procomic.net"))
}
fn resource(url: &Url) -> Option<(bool, i32)> {
    if !site(url) {
        return None;
    }
    let mut path = url
        .path_segments()?
        .filter(|s| !matches!(*s, "ar" | "en" | ""));
    let first = path.next()?;
    Some((
        first == "chapter",
        path.next_back()
            .unwrap_or(first)
            .rsplit('-')
            .next()?
            .parse()
            .ok()?,
    ))
}
fn path(base: &str, parts: &[&str]) -> Result<String, SourceError> {
    let mut url = Url::parse(base).map_err(|e| error(e.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::NotFound)?
        .extend(parts);
    Ok(url.into())
}
fn chapter_url(base: &str, c: &SChapter) -> Option<String> {
    let slug = c.memo.get("slug")?.as_str()?;
    let number = c.memo.get("number")?.as_str()?;
    path(
        base,
        &["ar", "chapter", &format!("{slug}-{number}-{}", c.url)],
    )
    .ok()
}
impl ProComic {
    #[must_use]
    pub fn new(
        net: Net,
        view: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: 8_891_921_907_305_143_070,
                name: NAME.into(),
                lang: "ar".into(),
                display_name: "ProComic (AR)".into(),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            view,
            now: Arc::new(now),
            genres: OnceCell::new(),
            token: Mutex::default(),
            popular: Mutex::default(),
            latest: Mutex::default(),
            search: Mutex::default(),
            show_locked: AtomicBool::default(),
            mirror: AtomicBool::default(),
            limit: RateLimit::default(),
            list_limit: RateLimit::default(),
        }
    }
    fn base(&self) -> &'static str {
        if self.mirror.load(Ordering::Relaxed) {
            MIRROR
        } else {
            BASE
        }
    }
    async fn api<T: DeserializeOwned>(&self, req: Request) -> Result<T, SourceError> {
        let req = req
            .header("Cookie", COOKIE)
            .header("Accept", "application/json")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Dest", "empty");
        let mut attempts = 0;
        loop {
            if matches!(self.net, Net::Host(_)) {
                if req
                    .url
                    .starts_with("https://procomic.pro/api/public/content?")
                {
                    self.list_limit.wait(1, 5);
                }
                self.limit.wait(3, 1);
            }
            match self.net.send(req.clone()).await {
                Err(SourceError::Io { .. }) if attempts < 3 => attempts += 1,
                result => {
                    return serde_json::from_slice(&result?.success()?.body)
                        .map_err(|e| error(e.to_string()));
                }
            }
        }
    }
    async fn content(&self, id: i32) -> Result<Content, SourceError> {
        self.api(Request::get(format!("{BASE}/api/public/content/{id}")))
            .await
    }
    async fn by_url(&self, url: &Url) -> Result<SManga, SourceError> {
        let (chapter, mut id) = resource(url).ok_or(SourceError::NotFound)?;
        if chapter {
            id = self
                .api::<ChapterRef>(Request::get(format!("{BASE}/api/public/chapters/{id}")))
                .await?
                .content_id;
        }
        let content = self.content(id).await?;
        if !content.readable() {
            return Err(SourceError::NotFound);
        }
        Ok(content.details())
    }
    async fn chapters(&self, m: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let field = |k: &str| {
            m.memo
                .get(k)
                .and_then(|v| v.as_str())
                .ok_or(SourceError::NotFound)
        };
        let slug = field("slug")?;
        let base = path(BASE, &["api", "public", field("type")?, &m.url, "chapters"])?;
        let show = self.show_locked.load(Ordering::Relaxed);
        let mut result = Vec::new();
        let mut page = 1;
        loop {
            let batch: Chapters = self
                .api(Request::get(format!(
                    "{base}?limit=100&order=desc&page={page}"
                )))
                .await?;
            result.extend(batch.data.into_iter().filter_map(|c| c.convert(slug, show)));
            if page >= batch.total.div_ceil(100) {
                return Ok(result);
            }
            page += 1;
        }
    }
}

#[async_trait]
impl Source for ProComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, &self.popular, "", "popular", &[]).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, &self.latest, "", "latest_chapter", &[])
            .await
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
            let mangas = match self.by_url(&url).await {
                Ok(m) => vec![m],
                Err(SourceError::NotFound | SourceError::Http { code: 404 }) => vec![],
                Err(e) => return Err(e),
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.listing(page, &self.search, query, "", filters).await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.filter_list().await)
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("showLockedChapters".into()),
            title: Some("إظهار الفصول المقفلة".into()),
            summary: Some(
                "الفصول التي تحتاج عملات أو رابط مختصر أو اشتراك لفتحها على الموقع".into(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_locked.load(Ordering::Relaxed)),
            default: false,
        }])
    }
    async fn set_preference(
        &self,
        index: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Bool(show)) = (index, value) {
            self.show_locked.store(show, Ordering::Relaxed);
        }
        self.preferences().await
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let backfill = fetch_chapters && !manga.memo.contains_key("type");
        if backfill {
            manga = self
                .content(manga.url.parse::<i32>().map_err(|e| error(e.to_string()))?)
                .await?
                .details();
        }
        if fetch_chapters {
            chapters = self.chapters(&manga).await?;
        }
        if details && !backfill {
            manga = self
                .content(manga.url.parse::<i32>().map_err(|e| error(e.to_string()))?)
                .await?
                .details();
        }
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
        let base = self.base();
        Ok((
            manga.and_then(|m| {
                path(
                    base,
                    &[
                        "ar",
                        &format!("{}-{}", m.memo.get("slug")?.as_str()?, m.url),
                    ],
                )
                .ok()
            }),
            chapters.iter().map(|c| chapter_url(base, c)).collect(),
        ))
    }
    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|u| resource(&u).is_some()))
    }
    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let manga = self
            .by_url(&Url::parse(url).map_err(|_error| SourceError::NotFound)?)
            .await
            .map_err(|e| {
                if matches!(e, SourceError::Http { code: 404 }) {
                    SourceError::NotFound
                } else {
                    e
                }
            })?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(chapter).await
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::NotFound)
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let result = self.download(page).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(result)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url, BASE).await
    }
}
