pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod parse;
mod reader;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::Category;
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct SinMh {
    site: Site,
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    categories: Mutex<Option<Vec<Category>>>,
    image_host: Mutex<Option<String>>,
}

impl SinMh {
    #[must_use]
    pub fn new(site: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            rate: RateLimit::default(),
            categories: Mutex::new(None),
            image_host: Mutex::new(None),
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, base) = self.doc(url).await?;
        parse::list(&document, &base)
    }

    fn cached_categories(&self) -> Option<Vec<Category>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_categories(&self) -> Option<Vec<Category>> {
        if let Some(categories) = self.cached_categories() {
            return Some(categories);
        }
        let (document, _) = self
            .doc(format!("{}/list/", self.site.base_url))
            .await
            .ok()?;
        let categories = parse::categories(&document).ok()?;
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories.clone());
        }
        Some(categories)
    }

    async fn reader_host(&self) -> Result<String, SourceError> {
        if let Some(host) = self.image_host.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(host);
        }
        let script = self
            .send(Request::get(format!("{}/js/config.js", self.site.base_url)))
            .await?
            .text();
        let host = reader::image_host_from_config(&script);
        if let Ok(mut guard) = self.image_host.lock() {
            *guard = Some(host.clone());
        }
        Ok(host)
    }
}

#[async_trait]
impl Source for SinMh {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let was_loaded = self.cached_categories().is_some();
        let categories = self.load_categories().await.unwrap_or_default();
        Ok(if was_loaded && !categories.is_empty() {
            filters::loaded(&categories)
        } else {
            filters::unloaded()
        })
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{}/list/click/?page={page}", self.site.base_url))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{}/list/update/?page={page}", self.site.base_url))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.is_empty() {
            let categories = self.load_categories().await.unwrap_or_default();
            let path = filters::list_path(&categories, filters, page);
            return self.list(format!("{}{path}", self.site.base_url)).await;
        }
        let mut url = Url::parse(&self.site.base_url)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.set_path("/search/");
        url.query_pairs_mut()
            .append_pair("keywords", query)
            .append_pair("page", &page.to_string());
        self.list(url.into()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self
            .doc(format!("{}{}", self.site.mobile_url, manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: parse::details(&document, &base)?,
            chapters: parse::chapters(&document, &base, self.site.reverse_chapters)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let mobile = &self.site.mobile_url;
        Ok((
            manga.map(|manga| format!("{mobile}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{mobile}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let reader = if self.site.desktop_reader {
            &self.site.base_url
        } else {
            &self.site.mobile_url
        };
        let host = self.reader_host().await?;
        let (document, _) = self.doc(format!("{reader}{}", chapter.url)).await?;
        reader::pages(&document, &host)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.send(Request::get(url)).await?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}

#[cfg(test)]
#[tokio::test]
async fn categories_are_available_on_reset() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for name in ["jiuermanhua", "manhuadui"] {
        let descriptor = sites::descriptor(&root.join(format!("sites/{name}.json"))).unwrap();
        let tape = root.join(format!("../record/{name}/zh/tape"));
        let source = SinMh::new(
            descriptor.sites.first().unwrap().clone(),
            Net::Tape(tape),
            Arc::new(|| 0),
        );
        assert!(matches!(
            source.filters().await.unwrap().last(),
            Some(Filter::Header { .. })
        ));
        let loaded = source.filters().await.unwrap();
        assert!(matches!(loaded.first(), Some(Filter::Header { .. })));
        assert!(matches!(loaded.get(1),Some(Filter::Select{values,..}) if values.len()>1));
        assert!(matches!(loaded.last(),Some(Filter::Select{name,..}) if name=="排序方式"));
    }
}
