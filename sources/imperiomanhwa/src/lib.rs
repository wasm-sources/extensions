mod filters;
mod reader;
mod series;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use percent_encoding::percent_decode_str;
use scraper::{Html, Selector};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use sites::Site;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Mutex;
use url::Url;

type Result<T> = std::result::Result<T, SourceError>;

#[expect(
    clippy::needless_pass_by_value,
    reason = "Used as a Result::map_err callback"
)]
fn error(e: impl ToString) -> SourceError {
    SourceError::Other(e.to_string())
}
fn url(text: &str) -> Result<Url> {
    Url::parse(text).map_err(error)
}

#[derive(Deserialize)]
struct Inertia<T> {
    component: String,
    props: T,
}

fn inertia<T: DeserializeOwned>(doc: &Html) -> Result<Inertia<T>> {
    let selector = Selector::parse("script[data-page=app]").map_err(error)?;
    let script = doc
        .select(&selector)
        .next()
        .ok_or_else(|| error("Missing Inertia page"))?;
    serde_json::from_str(&script.text().collect::<String>()).map_err(error)
}

#[derive(Deserialize)]
struct Listing {
    series: Vec<Book>,
    pagination: Pagination,
}
#[derive(Deserialize)]
struct Pagination {
    next: Option<String>,
}
#[derive(Deserialize)]
struct Book {
    url: String,
    title: String,
    cover: Option<String>,
}

pub struct ImperioManhwa {
    site: Site,
    info: SourceInfo,
    net: Net,
    view: Arc<dyn WebView>,
    reader: Mutex<()>,
    filters: Mutex<filters::Cache>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    hide: AtomicBool,
    limit: RateLimit,
}

enum Fetch<'a> {
    Document,
    Image,
    Xhr(Option<&'a str>),
}

impl ImperioManhwa {
    #[must_use]
    pub fn new(
        site: Site,
        net: Net,
        view: Arc<dyn WebView>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            supports_latest: true,
            is_configurable: true,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            view,
            reader: Mutex::default(),
            filters: Mutex::default(),
            now,
            hide: AtomicBool::new(true),
            limit: RateLimit::default(),
        }
    }

    fn base(&self) -> Result<Url> {
        url(&self.site.base_url)
    }
    fn local<'a>(&self, en: &'a str, es: &'a str) -> &'a str {
        if self.site.lang == "es" { es } else { en }
    }

    async fn send(&self, target: &Url, kind: Fetch<'_>) -> Result<Response> {
        let base = self.base()?;
        let host = base.host_str().ok_or_else(|| error("Invalid base host"))?;
        let same = target.host_str() == Some(host);
        if same && matches!(self.net, Net::Host(_)) {
            self.limit.wait(2, 1);
        }
        let site = if base.origin() == target.origin() {
            "same-origin"
        } else if same
            || target
                .host_str()
                .is_some_and(|h| h.ends_with(&format!(".{host}")))
        {
            "same-site"
        } else {
            "cross-site"
        };
        let mut req = Request::get(target.as_str());
        let (dest, mode, accept, priority, referer) = match kind {
            Fetch::Document => {
                req = req.header("Upgrade-Insecure-Requests", "1");
                (
                    "document",
                    "navigate",
                    "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7",
                    "u=0, i",
                    base.as_str(),
                )
            }
            Fetch::Image => (
                "image",
                "no-cors",
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
                "i",
                base.as_str(),
            ),
            Fetch::Xhr(from) => (
                "empty",
                "cors",
                "*/*",
                "u=1, i",
                from.unwrap_or(base.as_str()),
            ),
        };
        if target.scheme() == "https" {
            req = req
                .header("Referer", referer)
                .header("Sec-Fetch-Site", site)
                .header("Sec-Fetch-Dest", dest)
                .header("Sec-Fetch-Mode", mode);
            if dest == "document" {
                req = req.header("Sec-Fetch-User", "?1");
            }
            if dest == "image" && site == "cross-site" {
                req = req.header("Sec-Fetch-Storage-Access", "active");
            }
        }
        self.net
            .send(req.header("Accept", accept).header("Priority", priority))
            .await
    }

    async fn document(&self, target: &Url) -> Result<Response> {
        self.send(target, Fetch::Document).await?.success()
    }

    async fn props<T: DeserializeOwned>(&self, target: &Url) -> Result<T> {
        let response = self.document(target).await?;
        Ok(inertia::<T>(&Html::parse_document(&response.text()))?.props)
    }

    async fn listing(&self, target: &Url) -> Result<MangasPage> {
        let data: Listing = self.props(target).await?;
        Ok(MangasPage {
            has_next_page: data.pagination.next.is_some(),
            mangas: data
                .series
                .into_iter()
                .map(|book| SManga {
                    url: book.url,
                    title: Some(book.title),
                    thumbnail_url: book.cover,
                    ..SManga::default()
                })
                .collect(),
        })
    }

    fn library(&self, page: i32) -> Result<Url> {
        let mut target = self.base()?;
        if page > 1 {
            target.set_path(&format!("/manga/page/{page}/"));
        } else {
            target.set_path("/manga/");
        }
        Ok(target)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let path = manga
            .memo
            .get("path")
            .and_then(Value::as_str)
            .filter(|_| manga.url.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(&manga.url);
        format!("{}{path}", self.site.base_url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        let base = &self.site.base_url;
        if !chapter.url.contains('/')
            && let Some(path) = chapter.memo.get("mangaPath").and_then(Value::as_str)
        {
            return format!("{base}{}/{}/", path.trim_end_matches('/'), chapter.url);
        }
        format!("{base}{}", chapter.url)
    }

    fn path(&self, target: &Url) -> Option<String> {
        if !matches!(target.scheme(), "http" | "https")
            || target.host_str() != self.base().ok()?.host_str()
        {
            return None;
        }
        let mut parts = target.path_segments()?;
        if percent_decode_str(parts.next()?).decode_utf8_lossy() != "manga" {
            return None;
        }
        let slug = percent_decode_str(parts.next()?).decode_utf8_lossy();
        (!slug.is_empty() && slug != "page").then(|| format!("/manga/{slug}/"))
    }

    async fn by_url(&self, target: &Url) -> Result<Option<SManga>> {
        let Some(url) = self.path(target) else {
            return Ok(None);
        };
        Ok(Some(
            self.manga_update(
                SManga {
                    url,
                    ..SManga::default()
                },
                vec![],
                true,
                false,
            )
            .await?
            .manga,
        ))
    }
}

#[async_trait]
impl Source for ImperioManhwa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage> {
        let mut target = self.library(page)?;
        target.set_query(Some("orden=vistas"));
        self.listing(&target).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage> {
        self.listing(&self.library(page)?).await
    }
    async fn search(&self, page: i32, query: &str, filters: &[FilterChange]) -> Result<MangasPage> {
        if let Ok(target) = Url::parse(query)
            && matches!(target.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&target).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut target = if query.trim().is_empty() {
            let mut target = self.library(page)?;
            self.apply_filters(&mut target, filters).await;
            target
        } else {
            let mut target = self.base()?;
            target.set_path(&format!("/{}/", self.site.search_path));
            target.query_pairs_mut().append_pair("q", query);
            if page > 1 {
                target
                    .query_pairs_mut()
                    .append_pair("page", &page.to_string());
            }
            target
        };
        normalize_query(&mut target);
        self.listing(&target).await
    }

    async fn filters(&self) -> Result<Vec<Filter>> {
        self.build_filters().await
    }
    async fn preferences(&self) -> Result<Vec<Preference>> {
        Ok(vec![Preference::SwitchPreference {
            key: Some("removePremiumChapters".into()),
            title: Some(
                self.local("Hide locked chapters", "Filtrar capítulos VIP")
                    .into(),
            ),
            summary: Some(
                self.local(
                    "Hides VIP and other locked chapters",
                    "Oculta automáticamente los capítulos VIP",
                )
                .into(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.hide.load(Ordering::Relaxed)),
            default: true,
        }])
    }
    async fn set_preference(&self, position: usize, value: PrefValue) -> Result<Vec<Preference>> {
        if position == 0
            && let PrefValue::Bool(hide) = value
        {
            self.hide.store(hide, Ordering::Relaxed);
        }
        self.preferences().await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate> {
        self.update(manga, chapters, fetch_chapters).await
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>)> {
        Ok((
            manga.map(|m| self.manga_url(m)),
            chapters.iter().map(|c| Some(self.chapter_url(c))).collect(),
        ))
    }
    async fn is_resolvable(&self, input: &str) -> Result<bool> {
        Ok(Url::parse(input).is_ok_and(|u| self.path(&u).is_some()))
    }
    async fn resolve(&self, input: &str) -> Result<ResolvedResource> {
        let target = Url::parse(input).map_err(|_error| SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga: self.by_url(&target).await?.ok_or(SourceError::NotFound)?,
            chapter: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>> {
        self.pages(&self.chapter_url(chapter)).await
    }
    async fn image_url(&self, page: &Page) -> Result<String> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(&self, page: &Page, progress: Option<ProgressTx>) -> Result<Fetched> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }
    async fn fetch_thumbnail(&self, input: &str) -> Result<Fetched> {
        Ok(self
            .send(&url(input)?, Fetch::Image)
            .await?
            .success()?
            .into_fetched())
    }
}

fn normalize_query(target: &mut Url) {
    if let Some(query) = target.query() {
        let encoded = query.replace('+', "%20");
        target.set_query(Some(&encoded));
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
