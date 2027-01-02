#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{CatalogData, CatalogResponse, ChaptersResponse, FullManga, PagesResponse};
use crate::filters::{apply_filters, build_filters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://uamanga.com";
const SOURCE_ID: i64 = 8_262_111_335_053_311_567;
const CATALOG_PAGINATION: i32 = 24;
const PAGES_PAGINATION: i32 = 100;

pub struct UAManga {
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    filter_data: Mutex<Option<CatalogData>>,
}

impl UAManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: "UAManga".to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: "UAManga (UK)".to_owned(),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            _clock: clock,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filter_data(&self) -> Option<CatalogData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn preload_filter_data(&self) -> Result<(), SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/catalog")))
            .await?
            .success()?;
        let body = String::from_utf8(response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let data = parse_catalog_data(&body)?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data);
        }
        Ok(())
    }

    async fn get_catalog(
        &self,
        sort: &str,
        page: i32,
        query: Option<&str>,
        changes: Option<&[FilterChange]>,
    ) -> Result<MangasPage, SourceError> {
        let cached = self.cached_filter_data();
        let applied = apply_filters(sort, changes.unwrap_or(&[]), cached.as_ref());
        let mut url = Url::parse(&format!("{BASE_URL}/api/catalog"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in &applied.params {
                pairs.append_pair(key, value);
            }
            if let Some(q) = query
                && !q.trim().is_empty()
            {
                pairs.append_pair("q", q);
            }
            pairs.append_pair("sort", &applied.sort);
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("limit", &CATALOG_PAGINATION.to_string());
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let catalog: CatalogResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page = CATALOG_PAGINATION.saturating_mul(page) < catalog.total;
        let mangas = catalog
            .items
            .into_iter()
            .map(dto::CatalogManga::into_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_details(&self, slug: &str) -> Result<SManga, SourceError> {
        let url = format!("{BASE_URL}/api/titles/{slug}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let full: FullManga = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(full.into_smanga())
    }

    async fn fetch_chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let first_url = format!(
            "{BASE_URL}/api/titles/{slug}/chapters?page=1&sort=desc&perpage={PAGES_PAGINATION}"
        );
        let first_resp = self.net.send(Request::get(first_url)).await?.success()?;
        let first: ChaptersResponse = serde_json::from_slice(&first_resp.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut chapters: Vec<SChapter> = first
            .items
            .into_iter()
            .map(|ch| ch.into_schapter(slug))
            .collect();
        for page in 2..=first.pages {
            let url = format!(
                "{BASE_URL}/api/titles/{slug}/chapters?page={page}&sort=desc&perpage={PAGES_PAGINATION}"
            );
            let resp = self.net.send(Request::get(url)).await?.success()?;
            let data: ChaptersResponse = serde_json::from_slice(&resp.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            chapters.extend(data.items.into_iter().map(|ch| ch.into_schapter(slug)));
        }
        Ok(chapters)
    }
}

fn parse_catalog_data(html: &str) -> Result<CatalogData, SourceError> {
    let document = Html::parse_document(html);
    let selector = Selector::parse("script#catalog-data")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let script = document
        .select(&selector)
        .next()
        .ok_or_else(|| SourceError::Other("Не знайдено дані про жанри та теги".to_owned()))?;
    let text: String = script.text().collect();
    serde_json::from_str(text.trim()).map_err(|error| SourceError::Other(error.to_string()))
}

fn chapter_slug(chapter: &SChapter) -> Result<&str, SourceError> {
    chapter
        .memo
        .get("slug")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))
}

fn title_slug_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let base = Url::parse(BASE_URL).ok()?;
    if parsed.host_str() != base.host_str() {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
    if segments.first().copied() == Some("title")
        && let Some(&slug) = segments.get(1)
        && slug.len() > 1
    {
        return Some(slug.to_owned());
    }
    None
}

#[async_trait]
impl Source for UAManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_filter_data();
        if cached.is_none() {
            let _preloaded = self.preload_filter_data().await;
        }
        Ok(build_filters(cached.as_ref()))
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
        self.get_catalog("popular", page, None, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_catalog("updated", page, None, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_catalog("popular", page, Some(query), Some(filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let updated_manga = if details {
            self.fetch_details(&slug).await?
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            self.fetch_chapters(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| format!("{BASE_URL}/title/{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let slug = chapter_slug(chapter)?;
                let dashed = chapter.url.replace('.', "-");
                Ok(Some(format!("{BASE_URL}/title/{slug}/chapter-{dashed}")))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter_slug(chapter)?;
        let url = format!("{BASE_URL}/api/titles/{slug}/chapters/{}", chapter.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: PagesResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(data
            .pages
            .into_iter()
            .map(dto::PageDto::into_page)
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(title_slug_from_url(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Some(slug) = title_slug_from_url(url) else {
            return Err(SourceError::NotFound);
        };
        let manga = self.fetch_details(&slug).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
