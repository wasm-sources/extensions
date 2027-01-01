mod filters;
mod parse;
mod reader;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};
use ext_common::{Net, RateLimit, Request, Response};
use percent_encoding::percent_decode_str;
use tokio::sync::Mutex;
use url::Url;

use sites::Site;

pub struct CrunchyScanSt {
    info: SourceInfo,
    base: String,
    net: Net,
    webview: Arc<dyn WebView>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    verified_at: Mutex<i64>,
    limit: RateLimit,
}

fn decode(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().into_owned()
}
fn parse_url(value: &str) -> Result<Url, SourceError> {
    Url::parse(value).map_err(|e| SourceError::Other(e.to_string()))
}

impl CrunchyScanSt {
    #[must_use]
    pub fn new(
        site: Site,
        net: Net,
        webview: Arc<dyn WebView>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            info: SourceInfo {
                id: site.id,
                display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
                name: site.name,
                lang: site.lang,
                supports_latest: true,
                is_configurable: false,
                base_url: Some(site.base_url.clone()),
                home_url: Some(site.base_url.clone()),
            },
            base: site.base_url,
            net,
            webview,
            now,
            verified_at: Mutex::new(0),
            limit: RateLimit::default(),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) && !parse_url(&request.url)?.path().starts_with("/cdn/")
        {
            self.limit.wait(4, 1);
        }
        self.net.send(request).await
    }

    async fn document(&self, url: &str, reader: bool) -> Result<Response, SourceError> {
        let mut request=Request::get(parse_url(url)?.as_str())
 .header("Referer",format!("{}/",self.base))
 .header("Accept","text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7")
 .header("Upgrade-Insecure-Requests","1").header("Priority","u=0, i")
 .header("Sec-Fetch-Dest","document").header("Sec-Fetch-Mode","navigate").header("Sec-Fetch-Site","same-origin").header("Sec-Fetch-User","?1");
        if reader {
            request = request.header("Cache-Control", "no-cache");
        }
        self.send(request).await
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        sort: usize,
    ) -> Result<MangasPage, SourceError> {
        let url = filters::catalogue(&self.base, page, query, filters, sort);
        parse::catalogue(&self.document(&url, false).await?.success()?, page)
    }

    fn manga_path(&self, url: &Url) -> Option<String> {
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str() != Url::parse(&self.base).ok()?.host_str()
        {
            return None;
        }
        let mut parts = url.path_segments()?;
        Some(format!(
            "/{}/{}",
            decode(parts.next()?),
            decode(parts.next()?)
        ))
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(path) = self.manga_path(url) else {
            return Ok(None);
        };
        let response = self
            .document(&format!("{}{path}", self.base), false)
            .await?;
        if !(200..300).contains(&response.code) {
            return Ok(None);
        }
        parse::by_url(&response, path)
    }
}

#[async_trait]
impl Source for CrunchyScanSt {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &[], 2).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &[], 1).await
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
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.list(page, query, filters, 2).await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::list())
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .document(&format!("{}{}", self.base, manga.url), false)
            .await?
            .success()?;
        parse::update(&response, manga.url)
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{}{}", self.base, m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{}{}/1", self.base, c.url)))
                .collect(),
        ))
    }
    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| self.manga_path(&url).is_some()))
    }
    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let manga = self
            .by_url(&parse_url(url)?)
            .await?
            .ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(chapter).await
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (image, _) = self.reader(&page.url).await?;
        Ok(format!("{image}#{}", parse_url(&page.url)?.path()))
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) => url.clone(),
            None => self.image_url(page).await?,
        };
        let image = self.image(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
