mod dto;
mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    CategoriesResponse, CategoryDto, ChapterResponse, SeriesDto, SeriesListResponse, SeriesResponse,
};
use crate::filters::{browse_params, filter_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://okutoon.net";
const SOURCE_ID: i64 = 6_023_377_011_056_301_844;

pub struct Okutoon {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<CategoryDto>>>,
}

impl Okutoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "OkuToon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("OkuToon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<CategoryDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let request = Request::get(url.as_str())
            .header("Accept", "application/json")
            .header("User-Agent", "okhttp/4.12.0")
            .header("X-OkuToon-Client", "android");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn list(
        &self,
        page: i32,
        query: Option<&str>,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs = vec![("page", page.to_string())];
        if let Some(query) = query {
            pairs.push(("q", query.to_owned()));
        }
        pairs.extend(params.iter().map(|(key, value)| (*key, value.clone())));
        let url = api_url(&["series"], &pairs)?;
        let response: SeriesListResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: response.data.iter().map(SeriesDto::to_smanga).collect(),
            has_next_page: response.meta.page < response.meta.total_pages,
        })
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let response: CategoriesResponse = self.get_json(api_url(&["categories"], &[])?).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(response.data);
        }
        Ok(())
    }

    async fn fetch_series(&self, slug: &str) -> Result<crate::dto::SeriesDetailsDto, SourceError> {
        let response: SeriesResponse = self.get_json(api_url(&["series", slug], &[])?).await?;
        Ok(response.data)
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

fn api_url(segments: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
        path.extend(["api", "v1"]).extend(segments);
    }
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
    }
    Ok(url)
}

fn page_url(path: &str) -> Result<Url, SourceError> {
    Url::parse(&format!("{BASE_URL}{path}")).map_err(|error| SourceError::Other(error.to_string()))
}

fn slug_of(manga_url: &str) -> Result<String, SourceError> {
    page_url(manga_url)?
        .path_segments()
        .and_then(|mut segments| segments.next().map(str::to_owned))
        .ok_or_else(|| SourceError::Other(format!("no slug in {manga_url}")))
}

#[async_trait]
impl Source for Okutoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(filter_list(Some(genres.as_slice())));
        }
        let _preload = self.load_genres().await;
        Ok(filter_list(None))
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let params = [
            ("sort", "popular".to_owned()),
            ("period", "daily".to_owned()),
        ];
        self.list(page, None, &params).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, None, &[("sort", "updated".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres().unwrap_or_default();
        let params = browse_params(filters, &genres);
        let trimmed = query.trim();
        let query = (!trimmed.is_empty()).then_some(trimmed);
        self.list(page, query, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url)?;
        let series = self.fetch_series(&slug).await?;
        let mut details = series.to_smanga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: series.to_chapters(),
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = page_url(&chapter.url)?;
        let segments: Vec<&str> = chapter_url
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        let (Some(series), Some(number)) = (segments.first().copied(), segments.get(1).copied())
        else {
            return Err(SourceError::Other("chapter url without slugs".to_owned()));
        };
        let url = api_url(&["series", series, "chapters", number], &[])?;
        let response: ChapterResponse = self.get_json(url).await?;
        Ok(response
            .data
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url),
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
    fn query_spaces_are_percent_encoded_like_okhttp() {
        let url = api_url(&["series"], &[("q", "a b".to_owned())]).expect("url");
        assert_eq!(url.as_str(), "https://okutoon.net/api/v1/series?q=a%20b");
    }

    #[test]
    fn manga_slugs_are_the_first_path_segment() {
        assert_eq!(slug_of("/secret-lady").expect("slug"), "secret-lady");
    }
}
