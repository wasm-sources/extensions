mod dto;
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

use crate::dto::ApiTitlesResponse;
use crate::parse::{
    BASE_URL, chapter_url, document_base, parse_cards, parse_details, parse_pages, read_at,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_FETCH_HINT: &str = "「リセット」をタップしてフィルターを読み込む";

pub struct ComicMeteor {
    info: SourceInfo,
    net: Net,
}

impl ComicMeteor {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_760_875_295_931_980_663,
                name: "Kiraboshi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Kiraboshi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn manga_page(&self, request: Request) -> Result<MangasPage, SourceError> {
        let response = self.net.send(request).await?.success()?;
        let (mut mangas, read_at) = {
            let doc = Html::parse_document(&response.text());
            let base = document_base(&doc, &response.url)?;
            (parse_cards(&doc, &base)?, read_at(&doc)?)
        };
        let Some(read_at) = read_at else {
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        };
        let url = title_list_url(&response.url, &read_at);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let titles: ApiTitlesResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid title list JSON: {error}")))?;
        mangas.extend(titles.data.iter().map(crate::dto::ApiTitle::to_s_manga));
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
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

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn title_list_url(original: &str, read_at: &str) -> String {
    let mut url = format!(
        "{BASE_URL}/api/title-list?read_at={}",
        encode_query_value(read_at)
    );
    if let Ok(parsed) = Url::parse(original) {
        for (key, value) in parsed.query_pairs() {
            url.push('&');
            url.push_str(&encode_query_value(&key));
            url.push('=');
            url.push_str(&encode_query_value(&value));
        }
    }
    url
}

fn search_url(query: &str) -> String {
    format!("{BASE_URL}/search?word={}", encode_query_value(query))
}

#[async_trait]
impl Source for ComicMeteor {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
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
        self.manga_page(Request::get(format!("{BASE_URL}/titles")))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            format!("{BASE_URL}/titles")
        } else {
            search_url(query)
        };
        self.manga_page(Request::get(url)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let (mut details, chapters) = parse_details(&doc)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(chapter).ok())
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(chapter_url(chapter)?))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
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
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}
