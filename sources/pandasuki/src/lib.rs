mod dto;
mod html;
mod markdown;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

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

use crate::html::base_url_of;
use crate::parse::{
    BASE_URL, build_filters, chapter_page_url, manga_page_url, manhwa_api_url, parse_chapters,
    parse_details, parse_latest, parse_manhwa_list, parse_page_list, sort_options,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 831_719_512_603_467_994;

pub struct PandaSuki {
    info: SourceInfo,
    net: Net,
}

impl PandaSuki {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Panda Suki".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Panda Suki ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_manhwas(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let total_pages = response
            .header("x-wp-totalpages")
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?
            .parse::<i32>()
            .map_err(|error| {
                SourceError::Other(format!("java.lang.NumberFormatException: {error}"))
            })?;
        let mangas = parse_manhwa_list(&response.body)?;
        Ok(MangasPage {
            mangas,
            has_next_page: page < total_pages,
        })
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let doc = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn sort_state(filters: &[FilterChange]) -> Option<i32> {
        filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
    }
}

#[async_trait]
impl Source for PandaSuki {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = manhwa_api_url(page, None, "post_views", None);
        self.fetch_manhwas(url, page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        parse_latest(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (order_by, order) = sort_options(Self::sort_state(filters));
        let search = query.trim();
        let search = (!search.is_empty()).then_some(search);
        let url = manhwa_api_url(page, search, order_by, Some(order));
        self.fetch_manhwas(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&manga_page_url(&manga.url)).await?;
        let response_url = base.clone();
        let mut details = parse_details(&doc, &base, &response_url)?;
        details.initialized = true;
        let chapters = if fetch_chapters {
            parse_chapters(&doc, &base)?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| manga_page_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_page_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_page_url(&chapter.url)).await?;
        parse_page_list(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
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
}
