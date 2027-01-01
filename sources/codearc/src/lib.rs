mod filters;
mod parse;
mod reader;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use tokio::sync::Mutex;
use url::Url;

const NAME: &str = "Code Arc Mangas";
const BASE: &str = "https://mangas.codearctraducciones.com";
pub struct CodeArc {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    access: Mutex<Option<i64>>,
    cache: Mutex<reader::Cache>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

fn decoded(value: &str) -> std::borrow::Cow<'_, str> {
    percent_decode_str(value).decode_utf8_lossy()
}

fn manga_path(url: &Url) -> Option<String> {
    if url.host_str()? != "mangas.codearctraducciones.com"
        || !matches!(url.scheme(), "http" | "https")
    {
        return None;
    }
    let parts = url.path_segments()?.collect::<Vec<_>>();
    let slug = match parts.as_slice() {
        [first, slug, ..] if decoded(first) == "reader" => slug,
        [slug] if decoded(slug) != "reader" => slug,
        _ => return None,
    };
    (!slug.is_empty()).then(|| format!("/{}", decoded(slug)))
}

enum Fetch {
    Document,
    Image,
}

impl Fetch {
    fn request(&self, url: &str) -> Result<Request, SourceError> {
        let url = Url::parse(url).map_err(|e| SourceError::Other(e.to_string()))?;
        let request = Request::get(url.as_str());
        let request = match self {
            Self::Document => request
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7")
                .header("Upgrade-Insecure-Requests", "1")
                .header("Priority", "u=0, i"),
            Self::Image => request
                .header("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
                .header("Priority", "i"),
        };
        if url.scheme() != "https" {
            return Ok(request);
        }
        let site = match url.host_str() {
            Some("mangas.codearctraducciones.com") if url.port().is_none() => "same-origin",
            Some(host)
                if host == "codearctraducciones.com"
                    || host.ends_with(".codearctraducciones.com") =>
            {
                "same-site"
            }
            _ => "cross-site",
        };
        let request = request
            .header("Referer", format!("{BASE}/"))
            .header("Sec-Fetch-Site", site);
        Ok(match self {
            Self::Document => request
                .header("Sec-Fetch-Dest", "document")
                .header("Sec-Fetch-Mode", "navigate")
                .header("Sec-Fetch-User", "?1"),
            Self::Image => {
                let request = request
                    .header("Sec-Fetch-Dest", "image")
                    .header("Sec-Fetch-Mode", "no-cors");
                if site == "cross-site" {
                    request.header("Sec-Fetch-Storage-Access", "active")
                } else {
                    request
                }
            }
        })
    }
}

fn xhr(request: Request) -> Request {
    request
        .header("Accept", "*/*")
        .header("Priority", "u=1, i")
        .header("Referer", format!("{BASE}/"))
        .header("Sec-Fetch-Site", "same-origin")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Mode", "cors")
}

fn error(e: impl std::fmt::Display) -> SourceError {
    SourceError::Other(e.to_string())
}

impl CodeArc {
    #[must_use]
    pub fn new(
        net: Net,
        webview: Arc<dyn WebView>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: 5_491_278_213_927_672_737,
                name: NAME.into(),
                lang: "es".into(),
                display_name: format!("{NAME} (ES)"),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            webview,
            now: Arc::new(now),
            access: Mutex::default(),
            cache: Mutex::default(),
        }
    }

    async fn get(&self, url: &str, kind: Fetch) -> Result<Response, SourceError> {
        self.net.send(kind.request(url)?).await?.success()
    }

    async fn list(&self, url: &str, popular: Option<i32>) -> Result<MangasPage, SourceError> {
        parse::list(&self.get(url, Fetch::Document).await?, popular)
    }

    async fn rsc(&self, url: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(url).map_err(error)?;
        url.query_pairs_mut().append_key_only("_rsc");
        Ok(self
            .net
            .send(xhr(Request::get(url.as_str())).header("RSC", "1"))
            .await?
            .success()?
            .text())
    }

    async fn series(&self, path: &str) -> Result<String, SourceError> {
        let body = self.rsc(&format!("{BASE}{path}")).await?;
        let redirect =
            regex::Regex::new(r#""digest":"NEXT_REDIRECT;[a-z]+;([^;"]+);"#).map_err(error)?;
        if let Some(captures) = redirect.captures(&body) {
            return self.rsc(&captures[1]).await;
        }
        Ok(body)
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        parse::related(&self.series(&manga.url).await?)
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(path) = manga_path(url) else {
            return Ok(None);
        };
        Ok(parse::details(&self.series(&path).await?, path)?.map(|update| update.manga))
    }
}

#[async_trait]
impl Source for CodeArc {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(
            &format!("{BASE}/ranking?mode=popular&page={page}"),
            Some(page),
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("{BASE}/list?page={page}"), None).await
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
        let (url, api) = filters::search(page, query, filters)?;
        if api {
            let response = self.net.send(xhr(Request::get(url))).await?.success()?;
            return parse::search(&response.body);
        }
        self.list(&url, None).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::all())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        parse::details(&self.series(&manga.url).await?, manga.url)?.ok_or_else(|| {
            error("java.lang.IllegalStateException: Serie no encontrada, búscala de nuevo")
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| manga_path(&url).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let manga = self.by_url(&url).await?.ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = self
            .reader_pages(&format!("{BASE}{}", chapter.url), None)
            .await?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.imagen_url),
                music_key: None,
            })
            .collect())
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
        Ok(self.get(url, Fetch::Image).await?.into_fetched())
    }

    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
