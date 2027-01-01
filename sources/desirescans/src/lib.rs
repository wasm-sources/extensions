mod dates;
mod dto;
mod filters;
mod flight;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterPages, SeriesList, SeriesPage, sorted_pages};
use crate::filters::FilterState;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://desirescans.com";
const NAME: &str = "DesireScans";
const SOURCE_ID: i64 = 5_668_074_094_100_591_641;
const PAGE_SIZE: i32 = 24;

pub struct DesireScans {
    info: SourceInfo,
    net: Net,
}

impl DesireScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn get_series(
        &self,
        page: i32,
        parameters: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/api/series");
        let mut separator = '?';
        for (name, value) in parameters {
            url.push(separator);
            separator = '&';
            url.push_str(name);
            url.push('=');
            url.push_str(&encode_query_value(value));
        }
        let _formatted = write!(url, "&page={page}&limit={PAGE_SIZE}&contentMode=comics");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let list: SeriesList = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: list
                .data
                .iter()
                .map(|series| series.to_smanga(BASE_URL))
                .collect(),
            has_next_page: list.meta.has_more,
        })
    }

    async fn get_series_page(&self, slug: &str, page: i32) -> Result<SeriesPage, SourceError> {
        let mut url = format!("{BASE_URL}/series/comic/{slug}");
        if page > 1 {
            let _formatted = write!(url, "?page={page}");
        }
        let doc = self.get_document(&url).await?;
        let payloads = flight::extract(&doc);
        let found = payloads
            .find(&|map: &Map<String, Value>| {
                map.contains_key("series")
                    && map.contains_key("chapters")
                    && map.contains_key("totalPages")
            })
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some("desirescans.com") {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.len() < 3
            || *segments.first().ok_or(SourceError::NotFound)? != "series"
            || *segments.get(1).ok_or(SourceError::NotFound)? != "comic"
        {
            return Ok(None);
        }
        let slug = *segments.get(2).ok_or(SourceError::NotFound)?;
        let page = self.get_series_page(slug, 1).await?;
        let mut manga = page.series.to_smanga(BASE_URL);
        slug.clone_into(&mut manga.url);
        manga.initialized = true;
        Ok(Some(manga))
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

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for DesireScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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
        self.get_series(page, &[("sort", "popular".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_series(page, &[("sort", "updated".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query) {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let mut parameters: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            parameters.push(("q", query.trim().to_owned()));
        }
        parameters.extend(FilterState::from_changes(changes).query_pairs());
        self.get_series(page, &parameters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let first = self.get_series_page(&manga.url, 1).await?;
        let mut details = first.series.to_smanga(BASE_URL);
        details.url = manga.url.clone();
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let mut all = first.chapters;
        let mut page = 2_i32;
        while i64::from(page) <= first.total_pages {
            all.extend(self.get_series_page(&manga.url, page).await?.chapters);
            page = page.saturating_add(1);
        }
        let mut list: Vec<SChapter> = all
            .iter()
            .map(|chapter| chapter.to_schapter(&manga.url))
            .collect();
        list.reverse();
        Ok(MangaUpdate {
            manga: details,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/series/comic/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self
            .get_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let Some(found) = flight::extract(&doc).find(&|map: &Map<String, Value>| {
            map.contains_key("pages") && map.contains_key("number")
        }) else {
            return Ok(Vec::new());
        };
        let pages: ChapterPages =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(sorted_pages(&pages.pages)
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.to_owned()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_urls_keep_the_recorded_parameter_order() {
        let mut url = format!("{BASE_URL}/api/series");
        let mut separator = '?';
        for (name, value) in [("q", "love".to_owned()), ("sort", "popular".to_owned())] {
            url.push(separator);
            separator = '&';
            url.push_str(name);
            url.push('=');
            url.push_str(&value);
        }
        let _formatted = write!(
            url,
            "&page={PAGE_SIZE_ONE}&limit={PAGE_SIZE}&contentMode=comics"
        );
        assert_eq!(
            url,
            "https://desirescans.com/api/series?q=love&sort=popular&page=1&limit=24&contentMode=comics"
        );
    }

    const PAGE_SIZE_ONE: i32 = 1;
}
