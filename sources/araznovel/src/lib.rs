mod parse;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, OpenOptions, Page, PrefValue,
    Preference, ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
    WaitUntil, WebView,
};
use ext_common::webview::with_session;
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use scraper::Html;
use url::Url;

const NAME: &str = "ArazNovel";
const BASE: &str = "https://manga.araznovel.com";
const API: &str = "https://manga.araznovel.com/wp-json/aotori/v1/serie";
const SORT: &[(&str, &str); 4] = &[
    ("Son güncellenen", "latest"),
    ("En yeni", "new"),
    ("Popüler", "views"),
    ("Puan", "rating"),
];
const READER: &str =
    "document.querySelector('.ao-reader-images') ? document.documentElement.outerHTML : null";
const TIMEOUT: u32 = 60_000;

pub struct ArazNovel {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
}

fn slug(url: &Url) -> Option<String> {
    if url.host_str()? != "manga.araznovel.com" || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let mut parts = url
        .path_segments()?
        .map(|v| percent_decode_str(v).decode_utf8_lossy())
        .filter(|v| !v.trim().is_empty());
    if parts.next()? != "series" {
        return None;
    }
    Some(parts.next()?.into_owned())
}

fn chapter_url(chapter: &SChapter) -> Option<String> {
    let series = chapter.memo.get("series")?.as_str()?;
    let slug = chapter.memo.get("slug")?.as_str()?;
    Some(format!("{BASE}/series/{series}/{slug}/"))
}

fn other(error: impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

enum Fetch {
    Xhr,
    Document,
    Image,
}

impl Fetch {
    fn request(&self, url: &str) -> Result<Request, SourceError> {
        let url = Url::parse(url).map_err(other)?;
        let request = Request::get(url.as_str());
        let request = match self {
            Self::Xhr => request.header("Accept", "*/*"),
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
            Some("manga.araznovel.com") if url.port().is_none() => "same-origin",
            Some(host) if host == "araznovel.com" || host.ends_with(".araznovel.com") => {
                "same-site"
            }
            _ => "cross-site",
        };
        let request = request
            .header("Referer", format!("{BASE}/"))
            .header("Sec-Fetch-Site", site);
        Ok(match self {
            Self::Xhr => request
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Mode", "cors"),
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

impl ArazNovel {
    #[must_use]
    pub fn new(net: Net, webview: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 6_376_619_749_329_806_300,
                name: NAME.into(),
                lang: "tr".into(),
                display_name: format!("{NAME} (TR)"),
                supports_latest: true,
                is_configurable: false,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            webview,
        }
    }

    async fn get(&self, url: &str, kind: Fetch) -> Result<Response, SourceError> {
        self.net.send(kind.request(url)?).await?.success()
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.get(url, Fetch::Xhr).await?;
        serde_json::from_slice(&response.body).map_err(other)
    }

    async fn browse(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let list: parse::Listing = self
            .json(&format!("{API}?orderby={order}&page={page}"))
            .await?;
        list.page()
    }

    async fn details(&self, id: &str) -> Result<MangaUpdate, SourceError> {
        let details: parse::Details = self.json(&format!("{API}/{id}")).await?;
        Ok(details.update())
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(slug) = slug(url) else {
            return Ok(None);
        };
        let lookup = Url::parse_with_params(
            &format!("{BASE}/wp-json/wp/v2/manga"),
            [("slug", slug.as_str()), ("_fields", "id")],
        )
        .map_err(other)?;
        let matches: Vec<parse::WordPress> =
            self.json(&lookup.as_str().replace('+', "%20")).await?;
        let Some(first) = matches.first() else {
            return Ok(None);
        };
        Ok(Some(self.details(&first.id.to_string()).await?.manga))
    }

    async fn gate(&self, url: &str) -> Result<String, SourceError> {
        let options = OpenOptions::default().timeout_ms(TIMEOUT);
        let raw = with_session(self.webview.as_ref(), options, |session| async move {
            session.goto(url, &[], WaitUntil::DomContentLoaded).await?;
            session.wait_for_js(READER, TIMEOUT).await
        })
        .await
        .map_err(|error| {
            let message = error.to_string().to_ascii_lowercase();
            if message.contains("timeout") || message.contains("timed out") {
                other("İnsan doğrulaması geçilemedi, bölümü WebView'de açın")
            } else {
                error
            }
        })?;
        serde_json::from_str(&raw).map_err(other)
    }
}

#[async_trait]
impl Source for ArazNovel {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "latest").await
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
        if query.is_empty() {
            let sort = filters
                .iter()
                .find(|c| c.position == 1)
                .and_then(|c| c.select_state)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| SORT.get(i))
                .unwrap_or(&SORT[0]);
            return self.browse(page, sort.1).await;
        }
        let url =
            Url::parse_with_params(&format!("{API}/search"), [("query", query)]).map_err(other)?;
        let items = self.json(&url.as_str().replace('+', "%20")).await?;
        parse::Listing {
            items,
            has_more: false,
        }
        .page()
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Arama yaparken sıralama yok sayılır".into(),
            },
            Filter::Select {
                name: "Sırala".into(),
                values: SORT.iter().map(|(label, _)| (*label).into()).collect(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(&manga.url).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.and_then(|m| Some(format!("{BASE}/series/{}/", m.memo.get("slug")?.as_str()?))),
            chapters.iter().map(chapter_url).collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| slug(&url).is_some()))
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
        let url = chapter_url(chapter).ok_or(SourceError::NotFound)?;
        let response = self.get(&url, Fetch::Document).await?;
        {
            let document = Html::parse_document(&String::from_utf8_lossy(&response.body));
            if !parse::gated(&document)? {
                return parse::pages(&document);
            }
        }
        let rendered = self.gate(&url).await?;
        parse::pages(&Html::parse_document(&rendered))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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
