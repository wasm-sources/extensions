mod filters;
mod html;
mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{FilterData, filters, parse_filter_data, url_params};
use crate::html::{doc_base_url, strip_domain};
use crate::parse::{
    card_list, has_next_page, latest_home_cards, parse_chapter_page, parse_manga_page, parse_pages,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub struct FuzzyDoodle {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    filter_data: Mutex<Option<FilterData>>,
}

impl FuzzyDoodle {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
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
        Self {
            config,
            info,
            net,
            now,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filters(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/manga", self.config.base_url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let data = self.cached_filters().unwrap_or_default();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("title", query.trim());
            for (key, value) in url_params(&data, filters) {
                pairs.append_pair(key, &value);
            }
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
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

    async fn fetch_manga_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        Ok(MangasPage {
            mangas: card_list(&doc, &base)?,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn fetch_latest_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let home = self.config.latest_from_home_page;
        let url = if home {
            format!("{}/?page={page}", self.config.base_url)
        } else {
            format!("{}/latest?page={page}", self.config.base_url)
        };
        let (doc, base) = self.get_doc(url).await?;
        let mangas = if home {
            latest_home_cards(&doc, &base)?
        } else {
            card_list(&doc, &base)?
        };
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if url.host_str() != base.host_str()
            || segments.first().copied() != Some("manga")
            || segments.len() < 2
        {
            return Ok(None);
        }
        let (doc, page_base) = self.get_doc(url.to_string()).await?;
        let mut manga = parse_manga_page(doc, &page_base, (self.now)())?.details;
        manga.url = strip_domain(url.as_str());
        Ok(Some(manga))
    }

    async fn fetch_filter_data(&self) -> Result<FilterData, SourceError> {
        let (doc, _) = self
            .get_doc(format!("{}/manga", self.config.base_url))
            .await?;
        parse_filter_data(&doc)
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for FuzzyDoodle {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_page(format!("{}/manga?page={page}", self.config.base_url))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_latest_page(page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = self.search_url(page, query, filters)?;
        self.fetch_manga_page(url.to_string()).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.cached_filters() {
            return Ok(filters(&data));
        }
        if let Ok(data) = self.fetch_filter_data().await
            && let Ok(mut guard) = self.filter_data.lock()
        {
            *guard = Some(data);
        }
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let page = parse_manga_page(doc, &base, (self.now)())?;
        let mut chapters = page.chapters.chapters;
        let origin = base.to_string();
        let mut has_next = page.chapters.has_next;
        let mut number = 1;
        while has_next {
            number += 1;
            let (doc, base) = self.get_doc(format!("{origin}?page={number}")).await?;
            let next = parse_chapter_page(&doc, &base, (self.now)())?;
            chapters.extend(next.chapters);
            has_next = next.has_next;
        }
        Ok(MangaUpdate {
            manga: page.details,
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
        parse_pages(&doc, &base)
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
