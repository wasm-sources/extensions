#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::Html;
use url::Url;

use crate::filters::Category;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "90漫画网";
const BASE_URL: &str = "https://www.90mh.cc";
const MOBILE_URL: &str = "https://m.90mh.cc";
const SOURCE_IDS: &[(&str, i64)] = &[("zh", 491_516_884_240_375_076)];

pub struct JiulingManhua {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    categories: Mutex<Option<Vec<Category>>>,
}

impl JiulingManhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = SOURCE_IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(0, |(_, id)| *id);
        let info = SourceInfo {
            id,
            name: NAME.into(),
            lang: lang.into(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.into()),
            home_url: Some(BASE_URL.into()),
        };
        Self {
            info,
            net,
            rate: RateLimit::default(),
            categories: Mutex::new(None),
        }
    }

    fn cached_categories(&self) -> Option<Vec<Category>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    async fn send(&self, mut request: Request) -> Result<Response, SourceError> {
        request.url = Url::parse(&request.url)
            .map(String::from)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if matches!(self.net, Net::Host(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn fetch(&self, url: String) -> Result<(String, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((response.text(), base))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (text, base) = self.fetch(url).await?;
        parse::list(&Html::parse_document(&text), &base)
    }

    async fn load_categories(&self) -> Option<Vec<Category>> {
        if let Some(categories) = self.cached_categories() {
            return Some(categories);
        }
        let (text, _) = self.fetch(format!("{BASE_URL}/list/")).await.ok()?;
        let categories = parse::categories(&Html::parse_document(&text)).ok()?;
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories.clone());
        }
        Some(categories)
    }
}

#[async_trait]
impl Source for JiulingManhua {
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
        self.list(format!("{BASE_URL}/list/click/?page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE_URL}/list/update/?page={page}"))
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
            return self.list(format!("{BASE_URL}{path}")).await;
        }
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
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
        let (text, base) = self.fetch(format!("{MOBILE_URL}{}", manga.url)).await?;
        let (details, chapters) = parse::details(&Html::parse_document(&text), &base)?;
        Ok(MangaUpdate {
            manga: details,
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
            manga.map(|manga| format!("{MOBILE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{MOBILE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (text, base) = self.fetch(format!("{MOBILE_URL}{}", chapter.url)).await?;
        parse::pages(&Html::parse_document(&text), &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        if let Some(image) = &page.image_url {
            return Ok(image.clone());
        }
        let (text, base) = self.fetch(page.url.clone()).await?;
        parse::page_image(&Html::parse_document(&text), &base)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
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
