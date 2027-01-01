mod dto;
mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::{ListDto, MangaDto, PagesDto};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://yomu.com.br";
const API_URL: &str = "https://yomu.tauruus.com";
const SOURCE_ID: i64 = 1_497_838_059_713_668_619;
const API_PERMITS: usize = 5;
const MISSING_LOCATION: &str = "Atualize a lista de capítulos";

pub struct Sssscanlator {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    genres: Mutex<Option<Vec<String>>>,
}

impl Sssscanlator {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Yomu Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Yomu Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_api(&self, url: String) -> Result<Response, SourceError> {
        self.rate.wait(API_PERMITS, 1);
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.get_api(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let genres: Vec<String> = self.get_json(format!("{API_URL}/genres")).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
        Ok(())
    }

    async fn list(
        &self,
        page: i32,
        sort: Option<&str>,
        query: &str,
        params: Vec<(&'static str, String)>,
    ) -> Result<MangasPage, SourceError> {
        let url = list_url(page, sort, query, params)?;
        let result: ListDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: result
                .series
                .iter()
                .map(dto::SeriesDto::to_smanga)
                .collect(),
            has_next_page: result.has_next_page,
        })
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

fn list_url(
    page: i32,
    sort: Option<&str>,
    query: &str,
    params: Vec<(&'static str, String)>,
) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{API_URL}/list"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut pairs: Vec<(&str, String)> = vec![("page", page.to_string())];
    if let Some(sort) = sort {
        pairs.push(("sort", sort.to_owned()));
    }
    if !query.trim().is_empty() {
        pairs.push(("q", query.to_owned()));
    }
    pairs.extend(params);
    url.query_pairs_mut()
        .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())));
    Ok(url.as_str().replace('+', "%20"))
}

fn location(memo: &Map<String, Value>) -> Result<(String, String), SourceError> {
    let slug = memo.get("slug").and_then(Value::as_str);
    let number = memo.get("number").and_then(Value::as_str);
    match (slug, number) {
        (Some(slug), Some(number)) => Ok((slug.to_owned(), number.to_owned())),
        _ => Err(SourceError::Other(MISSING_LOCATION.to_owned())),
    }
}

fn chapter_page_url(chapter: &SChapter) -> Result<String, SourceError> {
    let (slug, number) = location(&chapter.memo)?;
    Ok(format!("{API_URL}/chapter/{slug}/{number}"))
}

fn chapter_web_url(chapter: &SChapter) -> Result<String, SourceError> {
    let (slug, number) = location(&chapter.memo)?;
    Ok(format!("{BASE_URL}/ler/{slug}/{number}"))
}

fn slug_of(manga_url: &str) -> &str {
    manga_url.rsplit('/').next().unwrap_or(manga_url)
}

#[async_trait]
impl Source for Sssscanlator {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(filters::filter_list(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(filters::filter_list(None))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, Some("popular"), "", Vec::new()).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, Some("newest"), "", Vec::new()).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filter_changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres();
        let params = filters::url_params(filter_changes, genres.as_deref());
        self.list(page, None, query, params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url);
        let details: MangaDto = self.get_json(format!("{API_URL}/manga/{slug}")).await?;
        Ok(MangaUpdate {
            manga: details.to_smanga(),
            chapters: details.chapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_web_url(chapter).map(Some))
            .collect::<Result<_, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: PagesDto = self.get_json(chapter_page_url(chapter)?).await?;
        Ok(pages.to_pages())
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
    fn list_urls_put_sort_before_query_and_encode_spaces() {
        let url = list_url(1, None, "a b", vec![("sort", "az".to_owned())]).expect("url");
        assert_eq!(url, "https://yomu.tauruus.com/list?page=1&q=a%20b&sort=az");
        let popular = list_url(2, Some("popular"), "", Vec::new()).expect("url");
        assert_eq!(popular, "https://yomu.tauruus.com/list?page=2&sort=popular");
    }

    #[test]
    fn manga_slugs_are_the_last_path_segment() {
        assert_eq!(slug_of("/obra/abc"), "abc");
        assert_eq!(slug_of("plain"), "plain");
    }
}
