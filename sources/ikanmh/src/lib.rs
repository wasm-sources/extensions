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

use crate::html::base_url_of;
use crate::parse::{
    MIRROR_TITLE, MIRRORS, PREFERRED_MIRROR, area_value, booklist_url, build_filters, end_value,
    has_next_page, list_page, parse_chapters, parse_details, parse_list_cards, parse_page_list,
    parse_search_cards, search_url, tag_value, update_url,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 8_826_152_585_666_516_354;

pub struct Ikanmh {
    info: SourceInfo,
    net: Net,
    mirror: Mutex<usize>,
}

impl Ikanmh {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let base_url = MIRRORS[0].1;
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "漫小肆韓漫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("漫小肆韓漫 ({})", lang.to_uppercase()),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            net,
            mirror: Mutex::new(0),
        }
    }

    fn mirror_index(&self) -> usize {
        self.mirror.lock().map_or(0, |index| *index)
    }

    fn base_url(&self) -> String {
        let index = self.mirror_index().min(MIRRORS.len() - 1);
        MIRRORS.get(index).unwrap_or(&MIRRORS[0]).1.to_owned()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url_of(&response.url)?;
        Ok((doc, base))
    }

    fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
        filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(PREFERRED_MIRROR.to_owned()),
            title: Some(MIRROR_TITLE.to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.mirror_index().to_string()),
            default: Some("0".to_owned()),
            entries: MIRRORS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
        }]
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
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
impl Source for Ikanmh {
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
            && let Ok(mut index) = self.mirror.lock()
        {
            *index = text
                .parse::<usize>()
                .unwrap_or(0)
                .min(MIRRORS.len().saturating_sub(1));
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = booklist_url(&self.base_url(), page, "全部", "-1", "-1");
        let (doc, base) = self.get_doc(url).await?;
        let mangas = parse_list_cards(&doc, &base)?;
        Ok(list_page(mangas, has_next_page(&doc)))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = update_url(&self.base_url(), page);
        let (doc, base) = self.get_doc(url).await?;
        let mangas = parse_list_cards(&doc, &base)?;
        Ok(list_page(mangas, has_next_page(&doc)))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            let url = search_url(&self.base_url(), trimmed);
            let (doc, base) = self.get_doc(url).await?;
            let mangas = parse_search_cards(&doc, &base)?;
            return Ok(list_page(mangas, false));
        }
        let url = booklist_url(
            &self.base_url(),
            page,
            tag_value(Self::select_state(filters, 0)),
            area_value(Self::select_state(filters, 1)),
            end_value(Self::select_state(filters, 2)),
        );
        let (doc, base) = self.get_doc(url).await?;
        let mangas = parse_list_cards(&doc, &base)?;
        Ok(list_page(mangas, has_next_page(&doc)))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let details = parse_details(&doc, &manga)?;
        let chapters = parse_chapters(&doc, &base)?;
        let mut details = details;
        details.initialized = true;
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_page_list(&doc)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
