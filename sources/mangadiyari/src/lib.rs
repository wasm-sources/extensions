#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod html;
mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ChapterPagesResponse, LatestUpdatesResponse, SeriesDetailsResponse, SeriesListResponse,
};
use crate::filters::{filter_list, genre_value, sort_value, status_value, type_value};
use crate::html::resolve_image;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Manga Diyarı";
const BASE_URL: &str = "https://mangadiyari.com";
const SOURCE_ID: i64 = 1_376_929_341_843_631_623;
const PAGE_SIZE: i32 = 24;

pub struct MangaDiyari {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

#[derive(Default)]
struct SeriesQuery {
    query: String,
    sort: String,
    series_type: String,
    status: String,
    genres: String,
}

impl MangaDiyari {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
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
            _now: now,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        dto::parse(&response.text())
    }

    async fn series_page(
        &self,
        page: i32,
        params: &SeriesQuery,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/api/series");
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if !params.query.trim().is_empty() {
            pairs.push(("search", params.query.trim().to_owned()));
        }
        if !params.genres.trim().is_empty() {
            pairs.push(("genre", params.genres.clone()));
        }
        pairs.push(("sort", params.sort.clone()));
        if !params.status.trim().is_empty() {
            pairs.push(("status", params.status.clone()));
        }
        if !params.series_type.trim().is_empty() {
            pairs.push(("type", params.series_type.clone()));
        }
        pairs.push(("limit", PAGE_SIZE.to_string()));
        pairs.push(("page", page.to_string()));
        for (index, (name, value)) in pairs.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            url.push_str(name);
            url.push('=');
            url.push_str(&query::query_encode(value));
        }
        let response: SeriesListResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: response
                .series
                .iter()
                .map(|series| series.to_smanga(BASE_URL))
                .collect(),
            has_next_page: response.has_more,
        })
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let slug = chapter
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter memo has no slug".to_owned()))?;
        let number = chapter
            .memo
            .get("number")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter memo has no number".to_owned()))?;
        Ok(format!("{BASE_URL}/seri/{slug}/bolum/{number}"))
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
impl Source for MangaDiyari {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.series_page(
            page,
            &SeriesQuery {
                sort: "popular".to_owned(),
                ..SeriesQuery::default()
            },
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/api/series/latest-updates?limit={PAGE_SIZE}&page={page}");
        let response: LatestUpdatesResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: response
                .updates
                .iter()
                .map(|series| series.to_smanga(BASE_URL))
                .collect(),
            has_next_page: response.has_more,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.series_page(
            page,
            &SeriesQuery {
                query: query.to_owned(),
                sort: sort_value(filters),
                series_type: type_value(filters),
                status: status_value(filters),
                genres: genre_value(filters),
            },
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/api/series/{}", manga.url);
        let details: SeriesDetailsResponse = self.get_json(url).await?;
        let mut details_chapters = details.chapters;
        details_chapters
            .sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        let slug = details.series.slug.clone();
        let mut updated = details.series.to_smanga(BASE_URL);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: details_chapters
                .iter()
                .map(|chapter| chapter.to_schapter(&slug))
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: ChapterPagesResponse = self
            .get_json(format!("{BASE_URL}/api/chapters/{}", chapter.url))
            .await?;
        let chapter_url = Self::chapter_url(chapter)?;
        let mut pages = response.pages;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(resolve_image(BASE_URL, &page.display_image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
