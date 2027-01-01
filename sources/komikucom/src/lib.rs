#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::{ChapterDetailDto, ChapterDto, ComicDto, ComicListResponse};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use filters::{FilterData, FilterResponse};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://01.komiku.asia/api/v2";
const BASE_URL: &str = "https://01.komiku.asia";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub struct Komikucom {
    info: SourceInfo,
    net: Net,
    now: Clock,
    filter_data: Mutex<Option<FilterData>>,
}

impl Komikucom {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 8_489_420_317_813_224_728,
                name: "Komiku.com".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Komiku.com ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filters(&self) -> Option<FilterData> {
        self.filter_data.lock().ok().and_then(|guard| guard.clone())
    }

    async fn filter_data(&self) -> Result<FilterData, SourceError> {
        if let Some(data) = self.cached_filters() {
            return Ok(data);
        }
        let response: FilterResponse = self.get("comics/filters").await?;
        let data = FilterData::from_response(response);
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(data)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        let request = Request::get(format!("{API_URL}/{path}"))
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "id-ID,id;q=0.9,en-US;q=0.8")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_query<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        pairs: &[(&str, String)],
    ) -> Result<T, SourceError> {
        let encoded = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())))
            .finish();
        self.get(&format!("{endpoint}?{encoded}")).await
    }

    async fn list(&self, sort: &str, page: i32) -> Result<MangasPage, SourceError> {
        let response: ComicListResponse = self
            .get_query(
                "comics",
                &[("sort", sort.to_owned()), ("page", page.to_string())],
            )
            .await?;
        Ok(response.into_page())
    }

    async fn comic(&self, slug: &str) -> Result<ComicDto, SourceError> {
        self.get(&format!("comics/{slug}")).await
    }
}

fn memo_id(manga: &SManga) -> Option<String> {
    match manga.memo.get("id")? {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

#[async_trait]
impl Source for Komikucom {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.cached_filters() {
            return Ok(data.filters());
        }
        let _preload = self.filter_data().await;
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("update", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let data = self.filter_data().await?;
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if !query.is_empty() {
            pairs.push(("q", query.to_owned()));
        }
        pairs.extend(data.query(filters));
        pairs.push(("page", page.to_string()));
        if query.is_empty() {
            let response: ComicListResponse = self.get_query("comics", &pairs).await?;
            return Ok(response.into_page());
        }
        let mangas: Vec<ComicDto> = self.get_query("comics/search", &pairs).await?;
        let mangas: Vec<SManga> = mangas.iter().map(ComicDto::to_smanga).collect();
        let has_next_page = !mangas.is_empty();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .split_once("/manga/")
            .map_or(manga.url.as_str(), |(_, rest)| rest)
            .trim_end_matches('/')
            .to_owned();
        let id = memo_id(&manga);
        let resolved = if fetch_chapters && id.is_none() {
            Some(self.comic(&slug).await?)
        } else {
            None
        };
        let mut updated = if let Some(comic) = &resolved {
            comic.to_smanga()
        } else if fetch_details {
            self.comic(&slug).await?.to_smanga()
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            let comic_id = id
                .or_else(|| resolved.as_ref().map(|comic| comic.id.to_string()))
                .ok_or_else(|| SourceError::Other("comic id missing".to_owned()))?;
            let numeric_id: i64 = comic_id
                .parse()
                .map_err(|error: std::num::ParseIntError| SourceError::Other(error.to_string()))?;
            let list: Vec<ChapterDto> = self.get(&format!("comics/{comic_id}/chapters")).await?;
            let now = (self.now)();
            list.iter()
                .map(|chapter| chapter.to_schapter(numeric_id, &slug, now))
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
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
            .map(|chapter| {
                let path = chapter
                    .memo
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or(chapter.url.as_str());
                Some(format!("{BASE_URL}{path}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut segments = chapter.url.split('/').filter(|part| !part.is_empty());
        let comic_id = segments.next().unwrap_or_default();
        let chapter_id = segments.next().unwrap_or_default();
        let detail: ChapterDetailDto = self
            .get(&format!("comics/{comic_id}/chapters/id/{chapter_id}"))
            .await?;
        Ok(detail.into_pages())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
}
