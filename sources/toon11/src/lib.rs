mod html;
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
    build_filters, collect_chapters, encode_uri, extract_image_list, find_script, has_pagination,
    image_lists, next_page_url, parse_details, parse_manga_list, search_by_filters_url,
    search_by_query_url,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.11toon.com";
const SOURCE_ID: i64 = 8_796_296_375_202_334_266;

pub struct Toon11 {
    info: SourceInfo,
    net: Net,
}

impl Toon11 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "11toon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("11toon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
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

    fn absolute_manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn absolute_chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/bbs{}", chapter.url)
    }

    async fn fetch_chapters(
        &self,
        mut chapters: Vec<SChapter>,
        next: Option<String>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut next = next;
        while let Some(url) = next {
            let (page, page_base) = self.get_doc(encode_uri(&url)).await?;
            collect_chapters(&page, &mut chapters);
            next = next_page_url(&page, &page_base);
        }
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn image_with_fallback(&self, url: &str) -> Result<Fetched, SourceError> {
        let (main, fallback) = url
            .split_once('#')
            .map_or((url, ""), |(head, fragment)| (head, fragment));
        if !fallback.starts_with("https://") {
            return self.fetch_to_file(main).await;
        }
        match self.net.send(Request::get(main)).await {
            Ok(response) if response.is_success() => Ok(response.into_fetched()),
            Ok(_) | Err(_) => self.fetch_to_file(fallback).await,
        }
    }
}

#[async_trait]
impl Source for Toon11 {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!(
                "{BASE_URL}/bbs/board.php?bo_table=toon_c&is_over=0"
            ))
            .await?;
        parse_manga_list(&doc, &base, false)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!(
                "{BASE_URL}/bbs/board.php?bo_table=toon_c&sord=&type=upd&page={page}"
            ))
            .await?;
        parse_manga_list(&doc, &base, true)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            search_by_filters_url(
                page,
                Self::select_state(filters, 2),
                Self::select_state(filters, 3),
                Self::select_state(filters, 4),
            )
        } else {
            search_by_query_url(query)
        };
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, true)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut details, collected, next) = {
            let (doc, base) = self
                .get_doc(encode_uri(&Self::absolute_manga_url(&manga)))
                .await?;
            let details = parse_details(&doc, &base)?;
            let mut collected = Vec::new();
            let mut next = None;
            if fetch_chapters {
                collect_chapters(&doc, &mut collected);
                if has_pagination(&doc) {
                    next = next_page_url(&doc, &base);
                }
            }
            (details, collected, next)
        };
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = if fetch_chapters {
            self.fetch_chapters(collected, next).await?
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
        let manga_url = manga.map(Self::absolute_manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::absolute_chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self
            .get_doc(encode_uri(&Self::absolute_chapter_url(chapter)))
            .await?;
        let Some(script) = find_script(&doc, "img_list") else {
            return Ok(Vec::new());
        };
        let (list_re, fallback_re) = image_lists();
        let images = extract_image_list(list_re, &script)?;
        let fallbacks = extract_image_list(fallback_re, &script)?;
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(match fallbacks.get(index) {
                    Some(fallback) => format!("https:{image}#https:{fallback}"),
                    None => format!("https:{image}"),
                }),
                music_key: None,
            })
            .collect())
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
        let fetched = self.image_with_fallback(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
