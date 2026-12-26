mod crypto;
mod filters;
mod reader;
mod series;
#[cfg(test)]
mod tests;

use async_trait::async_trait;
use ext_common::{
    Net, Request,
    api::{
        Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, ProgressTx, SChapter, SManga,
        Source, SourceError, SourceInfo,
    },
};
use serde::de::DeserializeOwned;
use series::{Chapters, Listing, Series};
use std::{sync::Mutex, time::Duration};
use url::Url;

const BASE: &str = "https://dilar.tube";
type Result<T> = std::result::Result<T, SourceError>;

fn error(e: impl std::fmt::Display) -> SourceError {
    SourceError::Other(e.to_string())
}

pub struct Dilar {
    info: SourceInfo,
    net: Net,
    categories: Mutex<Option<Vec<filters::Group>>>,
    hop: Duration,
    crypto: crypto::ResponseCrypto,
}

impl Dilar {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: 7_634_600_808_243_438_399,
                name: "Dilar".into(),
                lang: "ar".into(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Dilar (AR)".into(),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            categories: Mutex::default(),
            hop: Duration::from_secs(6),
            crypto: crypto::ResponseCrypto::new(),
        }
    }
    async fn api<T: DeserializeOwned>(&self, request: Request) -> Result<T> {
        let response = self
            .net
            .send(request.header("Referer", format!("{BASE}/")))
            .await?
            .success()?;
        serde_json::from_slice(&response.body).map_err(error)
    }
    async fn series(&self, id: &str) -> Result<Series> {
        self.api(Request::get(format!("{BASE}/api/series/{id}")))
            .await
    }
    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>> {
        let mut parts = url.path().split('/').skip(1);
        if url.host_str() != Some("dilar.tube")
            || !matches!(parts.next(), Some("series" | "reader"))
        {
            return Ok(None);
        }
        let Some(id) = parts.next().and_then(|s| s.parse::<i32>().ok()) else {
            return Ok(None);
        };
        let series = self.series(&id.to_string()).await?;
        Ok((!series.novel()).then(|| series.manga(true)))
    }
}

#[async_trait]
impl Source for Dilar {
    async fn set_preference(
        &self,
        _: usize,
        _: ext_common::api::PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>> {
        Err(SourceError::Unsupported)
    }
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn popular(&self, _: i32) -> Result<MangasPage> {
        let list: Listing = self
            .api(Request::get(format!("{BASE}/api/rankings")))
            .await?;
        Ok(list.page())
    }
    async fn latest(&self, page: i32) -> Result<MangasPage> {
        let list: Listing = self
            .api(Request::get(format!("{BASE}/api/series?page={page}")))
            .await?;
        Ok(list.page())
    }
    async fn filters(&self) -> Result<Vec<Filter>> {
        self.filter_list().await
    }
    async fn search(&self, page: i32, query: &str, filters: &[FilterChange]) -> Result<MangasPage> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let body = self.search_body(page, query, filters).await?;
        let list: Listing = self
            .api(
                Request::post(format!("{BASE}/api/search/filter"), body)
                    .header("Content-Type", "application/json")
                    .header("Origin", BASE),
            )
            .await?;
        Ok(list.page())
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        details: bool,
        requested: bool,
    ) -> Result<MangaUpdate> {
        let original = manga.url.clone();
        let id = original.rsplit_once('/').map_or(original.as_str(), |v| v.0);
        if details {
            manga = self.series(id).await?.manga(true);
        }
        manga.initialized = true;
        if requested {
            let list: Chapters = self
                .api(Request::get(format!("{BASE}/api/series/{id}/chapters")))
                .await?;
            chapters = list.flatten(&original)?;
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
    ) -> Result<(Option<String>, Vec<Option<String>>)> {
        Ok((
            manga.map(|m| format!("{BASE}/series/{}", m.url)),
            chapters
                .iter()
                .map(|c| reader::chapter_url(c).map(Some))
                .collect::<Result<_>>()?,
        ))
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>> {
        self.pages(chapter).await
    }
    async fn image_url(&self, page: &Page) -> Result<String> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(&self, page: &Page, progress: Option<ProgressTx>) -> Result<Fetched> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
        }
        Ok(image)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched> {
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE}/")))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::Dilar;
    use ext_common::{
        Net,
        api::{
            Http,
            guest::{Header, Sources},
        },
    };
    use std::sync::Arc;
    fn build(http: Arc<dyn Http>) -> Sources {
        vec![Box::new(Dilar::new(Net::Host(http)))]
    }
    ext_common::api::export_extension!(
        Header {
            pkg: "eu.kanade.tachiyomi.extension.ar.dilar",
            name: "Dilar",
            lang: "ar",
            version_code: 106025,
            content_warning: 0
        },
        build
    );
}
