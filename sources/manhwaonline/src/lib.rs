#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
mod parse;
mod query;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{SearchState, filters, latest_state, popular_state};
use crate::html::doc_base_url;
use crate::parse::{parse_chapters, parse_details, parse_list, parse_pages};
use crate::query::list_url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwa-online.com";
const MANGA_PATH: &str = "mangaPath";

pub struct Manhwaonline {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Manhwaonline {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_414_998_368_888_208_528,
                name: "ManhwaOnline".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ManhwaOnline ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let location = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, location, base))
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        state: &SearchState,
    ) -> Result<MangasPage, SourceError> {
        let (doc, _, base) = self.get_doc(&list_url(page, query, state)).await?;
        parse_list(&doc, &base)
    }

    async fn details(&self, manga: SManga) -> Result<(SManga, Vec<SChapter>), SourceError> {
        let url = format!("{BASE_URL}{}", manga_path(&manga)?);
        let (doc, location, base) = self.get_doc(&url).await?;
        let details = parse_details(manga, &doc, &base)?;
        let chapters = parse_chapters(&doc, &location)?;
        Ok((details, chapters))
    }
}

fn manga_path(manga: &SManga) -> Result<String, SourceError> {
    if manga.url.starts_with('/') {
        return Ok(manga.url.clone());
    }
    manga
        .memo
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("manga without a path".to_owned()))
}

fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    if chapter.url.starts_with('/') {
        return Ok(format!("{BASE_URL}{}", chapter.url));
    }
    let path = chapter
        .memo
        .get(MANGA_PATH)
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("chapter without a manga path".to_owned()))?;
    Ok(format!(
        "{BASE_URL}{}/{}/",
        path.trim_end_matches('/'),
        chapter.url
    ))
}

#[async_trait]
impl Source for Manhwaonline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &popular_state()).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &latest_state()).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.list(page, query, &SearchState::from_changes(filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut manga, chapters) = self.details(manga).await?;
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
        let manga_url = manga
            .map(|manga| manga_path(manga).map(|path| format!("{BASE_URL}{path}")))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _, base) = self.get_doc(&chapter_url(chapter)?).await?;
        parse_pages(&doc, &base)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page without image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}
