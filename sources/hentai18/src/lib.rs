mod filters;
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
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{
    LIST_FILTER_POSITION, LISTS, SORT_FILTER_POSITION, SORTS, TAG_FILTER_POSITION,
};
use crate::parse::{
    ReadPage, document_base, parse_chapters, parse_details, parse_manga_list, parse_pages,
    parse_read_page,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentai18.net";

pub struct Hentai18 {
    info: SourceInfo,
    net: Net,
}

impl Hentai18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_054_622_014_336_587_048,
                name: "Hentai18".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hentai18 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn list_url(path: &str, page: i32, sort: Option<&str>) -> String {
        let Ok(mut url) = Url::parse(&format!("{BASE_URL}/{path}")) else {
            return format!("{BASE_URL}/{path}");
        };
        if sort.is_some() || page > 1 {
            let mut pairs = url.query_pairs_mut();
            if let Some(sort) = sort {
                pairs.append_pair("sort", sort);
            }
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        url.into()
    }

    async fn get_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_document(url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url.host_str().unwrap_or_default();
        if host != "hentai18.net" {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first() != Some(&"read-hentai") {
            return Ok(None);
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        match parse_read_page(&response.text(), &response.url, url.path())? {
            ReadPage::Details(details) => Ok(Some(*details)),
            ReadPage::Series(series_path) => {
                let manga = SManga {
                    url: series_path,
                    ..SManga::default()
                };
                let update = self.manga_update(manga, Vec::new(), true, false).await?;
                Ok(Some(update.manga))
            }
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn search_url(query: &str) -> String {
        let Ok(mut url) = Url::parse(&format!("{BASE_URL}/search")) else {
            return format!("{BASE_URL}/search");
        };
        url.query_pairs_mut().append_pair("s", query);
        url.into()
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

fn select_state(filters: &[FilterChange], position: i32, default: usize) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default)
}

fn text_state(filters: &[FilterChange], position: i32) -> String {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn is_web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Hentai18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
        self.get_manga_list(Self::list_url("top-hentai", page, None))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(Self::list_url("new-manga-hentai", page, None))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = is_web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            return self.get_manga_list(Self::search_url(query.trim())).await;
        }
        let tag = text_state(changes, TAG_FILTER_POSITION)
            .trim()
            .to_lowercase()
            .replace(' ', "-");
        let path = if tag.is_empty() {
            let state = select_state(changes, LIST_FILTER_POSITION, 1);
            LISTS
                .get(state)
                .map(|(_, path)| (*path).to_owned())
                .ok_or_else(|| SourceError::Other("list filter index out of range".to_owned()))?
        } else {
            format!("tag/{tag}")
        };
        let sort_state = select_state(changes, SORT_FILTER_POSITION, 0);
        let sort = (path.starts_with("category/") || path.starts_with("tag/"))
            .then(|| SORTS.get(sort_state).and_then(|(_, sort)| *sort))
            .flatten();
        self.get_manga_list(Self::list_url(&path, page, sort)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_document(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
