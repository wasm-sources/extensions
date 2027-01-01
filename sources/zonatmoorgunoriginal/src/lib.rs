mod dto;
mod filters;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::Html;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::dto::{LibraryPageDto, SearchSuggestionDto};
use crate::filters::Genre;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://zonatmo.org";
const MANGA_URL_KEY: &str = "zonatmoorgunoriginal.mangaUrl";
const LIBRARY_PREFIX: &str = "/library/";
const NO_MANGA_FOUND: &str = "No se encontró la ficha del manga";

pub struct Zonatmoorgunoriginal {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl Zonatmoorgunoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_391_754_027_638_645_731,
                name: "ZonaTMO.org (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ZonaTMO.org (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        Ok(self.send(Request::get(url)).await?.text())
    }

    async fn get_xhr(&self, url: String) -> Result<String, SourceError> {
        let referer = format!("{BASE_URL}/biblioteca");
        let request = Request::get(url)
            .header("Referer", referer.as_str())
            .header("X-Requested-With", "XMLHttpRequest");
        Ok(self.send(request).await?.text())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let body = self.get_text(format!("{BASE_URL}/biblioteca")).await?;
        let genres = parse::genres(&Html::parse_document(&body))?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
        Ok(())
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !changes.is_empty() && self.cached_genres().is_none() {
            let _preload = self.load_genres().await;
        }
        let genres = self.cached_genres().unwrap_or_default();
        let url = filters::search_url(page, query, changes, &genres);
        let body = self.get_xhr(url).await?;
        let dto: LibraryPageDto =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        parse::library_page(&Html::parse_fragment(&dto.html))
    }

    async fn resolve_latest(&self, manga: &SManga) -> Result<String, SourceError> {
        let identity = parse::base()?
            .join(&manga.url)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let title = identity
            .query_pairs()
            .find(|(key, _)| *key == "title")
            .map(|(_, value)| value.into_owned())
            .or_else(|| manga.title.clone())
            .unwrap_or_default();
        let kind = identity
            .query_pairs()
            .find(|(key, _)| *key == "type")
            .map(|(_, value)| value.into_owned());
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("q", &title)
            .finish()
            .replace('+', "%20");
        let body = self
            .get_xhr(format!("{BASE_URL}/api/search/suggest?{query}"))
            .await?;
        let suggestions: Vec<SearchSuggestionDto> =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let raw = suggestions
            .iter()
            .find_map(|suggestion| suggestion.manga_url(&title, kind.as_deref()))
            .ok_or_else(|| SourceError::Other(NO_MANGA_FOUND.to_owned()))?;
        parse::canonical_path(raw)
    }
}

fn canonical_of(manga: &SManga) -> Option<String> {
    let memo = manga.memo.get(MANGA_URL_KEY).and_then(Value::as_str);
    memo.into_iter()
        .chain(std::iter::once(manga.url.as_str()))
        .find(|url| url.starts_with(LIBRARY_PREFIX))
        .map(str::to_owned)
}

#[async_trait]
impl Source for Zonatmoorgunoriginal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build(self.cached_genres().as_deref()))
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
        self.search_page(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let body = self
            .get_text(format!("{BASE_URL}/ultimas-subidas?page={page}"))
            .await?;
        parse::latest_page(&Html::parse_document(&body))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let canonical = match canonical_of(&manga) {
            Some(canonical) => canonical,
            None => self.resolve_latest(&manga).await?,
        };
        let body = self.get_text(format!("{BASE_URL}{canonical}")).await?;
        let doc = Html::parse_document(&body);
        let mut details = parse::details(&doc)?;
        details.url.clone_from(&manga.url);
        let mut memo = manga.memo.clone();
        memo.insert(MANGA_URL_KEY.to_owned(), Value::String(canonical));
        details.memo = memo;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse::chapters(&doc)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            let path = canonical_of(manga).unwrap_or_else(|| manga.url.clone());
            format!("{BASE_URL}{path}")
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self.get_text(format!("{BASE_URL}{}", chapter.url)).await?;
        parse::pages(&Html::parse_document(&body))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
