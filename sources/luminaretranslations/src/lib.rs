mod dto;
mod filters;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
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

use crate::dto::{ChapterDateDto, chapter_date_map};
use crate::filters::{Criteria, FilterData, LATEST, POPULAR};
use crate::html::base_url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://luminaretranslations.com";
const SOURCE_ID: i64 = 1_698_654_724_978_495_521;
const DATE_BATCH: usize = 100;

pub struct Luminaretranslations {
    info: SourceInfo,
    net: Net,
    filter_data: Mutex<Option<FilterData>>,
}

impl Luminaretranslations {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Luminare Translations".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Luminare Translations ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_filter_data(&self, data: FilterData) {
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data);
        }
    }

    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(response.text())
    }

    async fn browse(&self, criteria: &Criteria) -> Result<MangasPage, SourceError> {
        let body = self.get_text(&format!("{BASE_URL}/series/")).await?;
        let document = Html::parse_document(&body);
        let base = base_url(BASE_URL)?;
        let cards = dto::series_cards(&document, &base)?;
        self.store_filter_data(dto::filter_data(&document, &cards)?);
        let mangas = criteria
            .apply(cards)
            .into_iter()
            .map(dto::SeriesCard::into_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn chapter_dates(&self, ids: &[String]) -> Result<HashMap<String, i64>, SourceError> {
        let mut dates = Vec::new();
        for batch in ids.chunks(DATE_BATCH) {
            let url = date_url(batch)?;
            let body = self.get_text(url.as_str()).await?;
            let parsed: Vec<ChapterDateDto> = serde_json::from_str(&body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            dates.extend(parsed);
        }
        Ok(chapter_date_map(dates))
    }
}

fn date_url(ids: &[String]) -> Result<Url, SourceError> {
    let mut url = base_url(&format!("{BASE_URL}/wp-json/wp/v2/chapter"))?;
    url.query_pairs_mut()
        .append_pair("include", &ids.join(","))
        .append_pair("per_page", "100")
        .append_pair("_fields", "id,date_gmt");
    Ok(url)
}

fn series_url(slug: &str) -> String {
    format!("{BASE_URL}/series/{slug}/")
}

fn chapter_page_url(chapter: &SChapter) -> Option<String> {
    let series = chapter.memo.get("seriesSlug")?.as_str()?;
    Some(format!("{BASE_URL}/series/{series}/{}", chapter.url))
}

#[async_trait]
impl Source for Luminaretranslations {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list(self.cached_filter_data().as_ref()))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let criteria = Criteria::from_changes("", &[], None).with_sort(POPULAR);
        self.browse(&criteria).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let criteria = Criteria::from_changes("", &[], None).with_sort(LATEST);
        self.browse(&criteria).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let criteria = Criteria::from_changes(query, filters, self.cached_filter_data().as_ref());
        self.browse(&criteria).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let body = self.get_text(&series_url(&manga.url)).await?;
        let base = base_url(BASE_URL)?;
        let (mut details, rows) = dto::series_page(&manga.url, &body, &base, fetch_chapters)?;
        details.initialized = true;
        let chapters = match rows {
            Some(rows) => {
                let dates = self.chapter_dates(&dto::chapter_ids(&rows)).await?;
                dto::chapters(&manga.url, rows, &dates)
            }
            None => chapters,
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
        let manga_link = manga.map(|manga| series_url(&manga.url));
        let chapter_urls = chapters.iter().map(chapter_page_url).collect();
        Ok((manga_link, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = chapter_page_url(chapter)
            .ok_or_else(|| SourceError::Other("chapter has no series slug".to_owned()))?;
        let body = self.get_text(&url).await?;
        let document = Html::parse_document(&body);
        let base = base_url(BASE_URL)?;
        let images = dto::page_images(&document, &base)?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(&url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
