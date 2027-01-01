mod date;
mod dto;
mod markdown;
mod qwik;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterRoute, Series};
use crate::qwik::{Json, QwikData, first_loader, has_chapters, has_data, is_series_list};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://komikrealm.org";
const SOURCE_ID: i64 = 6_398_435_372_809_698_551;
const PAGE_SIZE: usize = 24;
const POPULAR_FUNCTION: &str = "BFnMU0fpdeM";
const LATEST_FUNCTION: &str = "aBKj8Qeh2MM";
const SEARCH_FUNCTION: &str = "HbSA6nELNQs";
const TYPES: &[&str] = &["manga", "manhwa", "manhua", "doujinshi"];

pub struct KomikRealm {
    info: SourceInfo,
    net: Net,
}

fn home_page() -> String {
    format!("{BASE_URL}/")
}

fn popular_page() -> String {
    format!("{BASE_URL}/popular/")
}

fn absolute(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn search_url(query: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot have a path".to_owned()))?
        .push("search")
        .push(query)
        .push("");
    Ok(url.to_string())
}

impl KomikRealm {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KomikRealm".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("KomikRealm ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_listing(
        &self,
        page_url: &str,
        function: &str,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let series = if page == 1 {
            Series::parse_list(&self.get_route_data(page_url, is_series_list).await?)?
        } else {
            self.load_more(page_url, function, page).await?
        };
        Ok(MangasPage {
            has_next_page: series.len() >= PAGE_SIZE,
            mangas: series.iter().map(Series::to_smanga).collect(),
        })
    }

    async fn load_more(
        &self,
        page_url: &str,
        function: &str,
        page: i32,
    ) -> Result<Vec<Series>, SourceError> {
        let mut url = Url::parse(page_url)
            .map_err(|error| SourceError::Other(format!("invalid url {page_url}: {error}")))?;
        url.query_pairs_mut().append_pair("qfunc", function);
        let body = format!(
            "{{\"_entry\":\"2\",\"_objs\":[\"\\u0002_#s_{function}\",{page},[\"0\",\"1\"]]}}"
        );
        let request = Request::post(url.to_string(), body.into_bytes())
            .header("Content-Type", "application/qwik-json")
            .header("X-QRL", function);
        let response = self.net.send(request).await?.success()?;
        Series::parse_list(&parse_qwik(&response.text())?)
    }

    async fn get_route_data(
        &self,
        page_url: &str,
        predicate: fn(&Json) -> bool,
    ) -> Result<Json, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{page_url}q-data.json")))
            .await?
            .success()?;
        first_loader(&parse_qwik(&response.text())?, predicate).cloned()
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if url.host() != base.host()
            || segments.len() < 2
            || !TYPES.contains(segments.first().ok_or(SourceError::NotFound)?)
        {
            return Ok(None);
        }
        let manga = SManga {
            url: format!(
                "/{}/{}/",
                *segments.first().ok_or(SourceError::NotFound)?,
                *segments.get(1).ok_or(SourceError::NotFound)?
            ),
            ..SManga::default()
        };
        Ok(Some(self.fetch_manga_update(manga).await?.manga))
    }

    async fn fetch_manga_update(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let route = self
            .get_route_data(&absolute(&manga.url), has_chapters)
            .await?;
        let series = Series::parse(&route)?;
        let mut details = series.to_details();
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: series.to_schapters(),
            related: None,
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

fn parse_qwik(text: &str) -> Result<Json, SourceError> {
    let data: QwikData = serde_json::from_str(text)
        .map_err(|error| SourceError::Other(format!("invalid Qwik data: {error}")))?;
    data.decode()
}

#[async_trait]
impl Source for KomikRealm {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        self.get_listing(&popular_page(), POPULAR_FUNCTION, page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing(&home_page(), LATEST_FUNCTION, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let manga = self.get_manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        if query.trim().is_empty() {
            return self.popular(page).await;
        }
        self.get_listing(&search_url(query.trim())?, SEARCH_FUNCTION, page)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| absolute(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(absolute(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let route = self
            .get_route_data(&absolute(&chapter.url), has_data)
            .await?;
        Ok(ChapterRoute::parse(&route)?
            .pages()?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_url_appends_the_trimmed_query_as_a_path() {
        assert_eq!(
            search_url("love").unwrap(),
            "https://komikrealm.org/search/love/"
        );
        assert_eq!(
            search_url("full moon").unwrap(),
            "https://komikrealm.org/search/full%20moon/"
        );
    }

    #[test]
    fn list_pages_load_from_the_routes_own_data_file() {
        assert_eq!(
            format!("{}q-data.json", popular_page()),
            "https://komikrealm.org/popular/q-data.json"
        );
        assert_eq!(
            format!("{}q-data.json", home_page()),
            "https://komikrealm.org/q-data.json"
        );
    }
}
