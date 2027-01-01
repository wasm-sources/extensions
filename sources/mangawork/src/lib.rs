mod filters;
mod html;
mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{filters as filter_list, multipart, query as query_params};
use crate::html::doc_base_url;
use crate::parse::{
    Button, Container, DateFormat, Listing, pages, read_details, read_listing, search_page,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const POPULAR_ORDER: &str = "popular";
const LATEST_ORDER: &str = "update";
const SEARCH_ORDER: &str = "title";

pub struct MangaWork {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl MangaWork {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self { config, info, net }
    }

    fn root(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    fn date_format(&self) -> DateFormat {
        if self.config.quirks.contains(&Quirk::PortugueseChapterDates) {
            DateFormat::PortugueseMonths
        } else {
            DateFormat::Numeric
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn series_url(
        &self,
        page: i32,
        search: &str,
        changes: &[FilterChange],
        default_order: &str,
    ) -> Result<Url, SourceError> {
        let root = self.root();
        let series = self.config.series_path.trim_matches('/');
        let path = if page > 1 {
            format!("{root}/{series}/page/{page}/")
        } else {
            format!("{root}/{series}/")
        };
        let mut url = Url::parse(&path).map_err(|error| SourceError::Other(error.to_string()))?;
        let params = query_params(&self.config, changes, default_order);
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("title", search);
            pairs.append_pair("order", &params.order);
            pairs.append_pair("status", &params.status);
            pairs.append_pair("type", &params.kind);
            for (name, value) in &params.extras {
                pairs.append_pair(name, value);
            }
        }
        Ok(url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn series(
        &self,
        page: i32,
        search: &str,
        changes: &[FilterChange],
        default_order: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = self.series_url(page, search, changes, default_order)?;
        let (doc, base) = self.get_doc(url.to_string()).await?;
        search_page(&doc, &base)
    }

    async fn fetch_chapter_page(
        &self,
        referer: &str,
        container: &Container,
        button: &Button,
        page: i32,
    ) -> Result<Listing, SourceError> {
        let parts = [
            ("action", "load_chapters".to_owned()),
            ("post_id", container.post_id.clone()),
            ("count", container.count.clone()),
            ("paged", button.paged.clone()),
            ("order", button.order.clone()),
        ];
        let (content_type, body) = multipart(&parts);
        let url = format!("{}/wp-admin/admin-ajax.php", self.root());
        let response = self
            .net
            .send(
                Request::post(url, body)
                    .header("Content-Type", content_type)
                    .header("Referer", referer)
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        read_listing(&doc, &base, page, self.date_format())
    }

    async fn all_chapters(
        &self,
        referer: &str,
        listing: Listing,
    ) -> Result<Vec<SChapter>, SourceError> {
        let Listing {
            container,
            mut chapters,
            mut next,
        } = listing;
        let Some(container) = container else {
            return Ok(chapters);
        };
        let mut requested = HashSet::new();
        while let Some(button) = next.take() {
            if !requested.insert(button.paged.clone()) {
                break;
            }
            let page = button.paged.parse::<i32>().unwrap_or(1);
            let page_listing = self
                .fetch_chapter_page(referer, &container, &button, page)
                .await?;
            chapters.extend(page_listing.chapters);
            next = page_listing.next;
        }
        Ok(distinct_by_url(chapters))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn distinct_by_url(chapters: Vec<SChapter>) -> Vec<SChapter> {
    let mut seen = HashSet::new();
    chapters
        .into_iter()
        .filter(|chapter| seen.insert(chapter.url.clone()))
        .collect()
}

#[async_trait]
impl Source for MangaWork {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series(page, "", &[], POPULAR_ORDER).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series(page, "", &[], LATEST_ORDER).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.series(page, query, filters, SEARCH_ORDER).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(&self.config))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let referer = self.manga_url(&manga);
        let details = {
            let (doc, base) = self.get_doc(referer.clone()).await?;
            read_details(&doc, &base, 1, self.date_format())?
        };
        let chapters = if fetch_chapters {
            self.all_chapters(&referer, details.listing).await?
        } else {
            chapters
        };
        let mut manga = details.manga;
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
