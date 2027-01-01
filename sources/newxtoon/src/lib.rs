mod dto;
mod html;
mod parse;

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

use crate::dto::ChapterListDto;
use crate::html::base_url_of;
use crate::parse::{
    DEFAULT_BASE_URL, FILTERS, PREF_DIALOG_MESSAGE, PREF_OVERRIDE_BASE_URL, PREF_TITLE,
    build_filters, chapter_list_url, comics_url, filter_value, filtered_comics_url, manga_url,
    parse_comic_list, parse_manga_details, parse_page_list, sanitize_base_url, search_url,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 1_562_897_350_957_827_542;

pub struct Newxtoon {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

impl Newxtoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "NewXToon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("NewXToon ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((doc, base))
    }

    async fn get_comic_list(&self, sort: &str, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(comics_url(&self.current_base_url(), sort, page))
            .await?;
        parse_comic_list(&doc, &base)
    }

    async fn get_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let base = self.current_base_url();
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let url = chapter_list_url(&base, &manga.url, page);
            let response = self
                .net
                .send(Request::get(url).header("Accept", "application/json"))
                .await?
                .success()?;
            let parsed: ChapterListDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            for chapter in &parsed.chapters {
                chapters.push(chapter.to_schapter(&manga.url));
            }
            if !parsed.has_more {
                break;
            }
            page += 1;
        }
        Ok(chapters)
    }

    fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
        filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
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

#[async_trait]
impl Source for Newxtoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut base_url) = self.base_url.lock()
        {
            *base_url = sanitize_base_url(&text, DEFAULT_BASE_URL);
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comic_list("popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comic_list("latest", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.current_base_url();
        let trimmed = query.trim();
        let url = if trimmed.is_empty() {
            let mut pairs: Vec<(&str, &str)> = Vec::new();
            for (offset, filter) in FILTERS.iter().enumerate() {
                let position = i32::try_from(offset).unwrap_or(i32::MAX) + 1;
                if let Some(value) = filter_value(filter, Self::select_state(filters, position)) {
                    pairs.push((filter.param, value));
                }
            }
            filtered_comics_url(&base, &pairs, page)
        } else {
            search_url(&base, query, page)
        };
        let (doc, doc_base) = self.get_doc(url).await?;
        parse_comic_list(&doc, &doc_base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let (doc, base) = self
                .get_doc(manga_url(&self.current_base_url(), &manga.url))
                .await?;
            let mut details = parse_manga_details(&doc, &manga, &base)?;
            details.initialized = true;
            Some(details)
        } else {
            None
        };
        let chapters = if fetch_chapters {
            self.get_chapter_list(&manga).await?
        } else {
            chapters
        };
        let mut updated = details.unwrap_or_else(|| manga.clone());
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.current_base_url();
        let manga_url = manga.map(|manga| manga_url(&base, &manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{}{}", self.current_base_url(), chapter.url))
            .await?;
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
