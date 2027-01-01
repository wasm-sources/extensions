mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use dto::{ApiResponse, ChapterList, Latest, Reader, SeriesDetails, SeriesList};
use filters::{Genre, Genres, SORTS, STATUSES, TYPES};

const BASE_URL: &str = "https://toontaku.com";
const IMAGE_CHAPTER: &str = "IMAGE_CHAPTER";
const POPULAR_SORT: (&str, &str) = SORTS[0].1;

pub struct Toontaku {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    latest_cursor: Mutex<Option<String>>,
    genres: Mutex<Option<(i64, Vec<Genre>)>>,
    genre_failures: tokio::sync::Mutex<u8>,
    requests: Mutex<VecDeque<Instant>>,
}

impl Toontaku {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 8_871_964_332_446_395_715,
                name: "Toontaku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Toontaku ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            latest_cursor: Mutex::new(None),
            genres: Mutex::new(None),
            genre_failures: tokio::sync::Mutex::new(0),
            requests: Mutex::new(VecDeque::new()),
        }
    }

    fn wait_for_request_slot(&self) -> Result<(), SourceError> {
        if matches!(self.net, Net::Tape(_)) {
            return Ok(());
        }
        loop {
            let wait = {
                let mut requests = self
                    .requests
                    .lock()
                    .map_err(|error| other(error.to_string()))?;
                let now = Instant::now();
                let period = Duration::from_secs(1);
                while requests
                    .front()
                    .is_some_and(|&when| now.duration_since(when) >= period)
                {
                    requests.pop_front();
                }
                if requests.len() < 2 {
                    requests.push_back(now);
                    return Ok(());
                }
                requests.front().map_or(Duration::ZERO, |&when| {
                    period.saturating_sub(now.duration_since(when))
                })
            };
            std::thread::sleep(wait);
        }
    }

    async fn get(&self, request: Request) -> Result<Response, SourceError> {
        self.wait_for_request_slot()?;
        self.net
            .send(request.header("Referer", format!("{BASE_URL}/")))
            .await?
            .success()
    }

    async fn json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .get(
                Request::get(url)
                    .header("Accept", "*/*")
                    .header("Cache-Control", "max-age=600"),
            )
            .await?;
        serde_json::from_slice(&response.body).map_err(|error| other(error.to_string()))
    }

    async fn data<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        Ok(self.json::<ApiResponse<T>>(url).await?.data)
    }

    async fn details(&self, slug: &str) -> Result<SManga, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/api/series/slug/{slug}"))
            .map_err(|error| other(error.to_string()))?;
        Ok(self.data::<SeriesDetails>(url.into()).await?.series.into())
    }

    async fn series_page(
        &self,
        page: i32,
        sort: (&str, &str),
        mut params: Vec<(&str, &str)>,
    ) -> Result<MangasPage, SourceError> {
        let page = page.to_string();
        params.extend([
            ("page", page.as_str()),
            ("limit", "24"),
            ("sortBy", sort.0),
            ("sortOrder", sort.1),
            ("contentKind", IMAGE_CHAPTER),
        ]);
        let data: SeriesList = self.data(api_url("series", &params)).await?;
        Ok(MangasPage {
            mangas: data.series.into_iter().map(Into::into).collect(),
            has_next_page: data.page < data.total_pages,
        })
    }
}

#[async_trait]
impl Source for Toontaku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let now = (self.now)();
        let (filters, fresh) = {
            let genres = self
                .genres
                .lock()
                .map_err(|error| other(error.to_string()))?;
            (
                filters::build(genres.as_ref().map(|(_, genres)| genres.as_slice())),
                genres
                    .as_ref()
                    .is_some_and(|(updated, _)| now.saturating_sub(*updated) <= 259_200_000),
            )
        };
        if !fresh
            && let Ok(mut failures) = self.genre_failures.try_lock()
            && *failures < 3
        {
            match self.json::<Genres>(api_url("filters", &[])).await {
                Ok(data) => {
                    *self
                        .genres
                        .lock()
                        .map_err(|error| other(error.to_string()))? =
                        Some(((self.now)(), data.genres));
                    *failures = 0;
                }
                Err(_) => *failures += 1,
            }
        }
        Ok(filters)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, POPULAR_SORT, Vec::new()).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut params = vec![("limit", "60")];
        let cursor = {
            let mut cursor = self
                .latest_cursor
                .lock()
                .map_err(|error| other(error.to_string()))?;
            if page == 1 {
                *cursor = None;
            }
            cursor.clone()
        };
        if page > 1 {
            params.push((
                "cursor",
                cursor
                    .as_deref()
                    .ok_or_else(|| other("Sayfa bulunamadı, listeyi yenileyin"))?,
            ));
        }
        let data: Latest = self.data(api_url("chapters/new", &params)).await?;
        *self
            .latest_cursor
            .lock()
            .map_err(|error| other(error.to_string()))? = data.next_cursor;
        let mangas = data
            .items
            .into_iter()
            .filter(|item| item.content_kind == IMAGE_CHAPTER)
            .map(Into::into)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: !data.is_end,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = if let Some(slug) = series_slug(&url) {
                vec![self.details(&slug).await?]
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut params = Vec::new();
        if !query.is_empty() {
            params.push(("search", query));
        }
        for (key, value) in [
            ("type", filters::selection(changes, 1, &TYPES)),
            ("status", filters::selection(changes, 2, &STATUSES)),
        ] {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                params.push((key, value));
            }
        }
        let genres = self
            .genres
            .lock()
            .map_err(|error| other(error.to_string()))?
            .as_ref()
            .map(|(_, genres)| filters::genres(changes, genres));
        if let Some(genres) = genres.as_deref().filter(|genres| !genres.is_empty()) {
            params.push(("includeGenres", genres));
        }
        if changes
            .iter()
            .rev()
            .find(|change| change.position == 3)
            .and_then(|change| change.check_box_state)
            == Some(true)
        {
            params.push(("onlyFree", "true"));
        }
        let sort = filters::selection(changes, 0, &SORTS).unwrap_or(POPULAR_SORT);
        self.series_page(page, sort, params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)",
            ));
        }
        let slug = manga.url.clone();
        let mut manga = if fetch_details || manga.memo.get("id").is_none_or(Value::is_null) {
            self.details(&slug).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let id = memo_string(&manga.memo, "id").ok_or_else(|| other("Missing series id"))?;
            let url = api_url(
                &format!("chapters/series/{id}"),
                &[
                    ("limit", "2000"),
                    ("sortBy", "chapterNumber"),
                    ("sortOrder", "desc"),
                ],
            );
            let data: ChapterList = self.data(url).await?;
            data.chapters
                .into_iter()
                .map(|chapter| chapter.into_chapter(&slug))
                .collect()
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/seri/{}", manga.url));
        let chapters = chapters
            .iter()
            .map(|chapter| {
                let slug = memo_string(&chapter.memo, "slug")?;
                let number = memo_string(&chapter.memo, "number")?;
                Some(format!("{BASE_URL}/seri/{slug}/bolum/{number}"))
            })
            .collect();
        Ok((manga_url, chapters))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let locked = memo_string(&chapter.memo, "locked")
            .and_then(|value| value.parse::<bool>().ok())
            .ok_or_else(|| other("Missing or invalid locked flag"))?;
        if locked {
            return Err(other(
                "Bu bölüm kilitli, açmak için sitede oturum açıp satın almanız gerekiyor",
            ));
        }
        let url = api_url(
            &format!("chapters/{}", chapter.url),
            &[("increment_view", "false")],
        );
        let data: Reader = self.data(url).await?;
        Ok(data
            .image_urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        self.fetch_thumbnail(&self.image_url(page).await?).await
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .get(Request::get(url).header(
                "Accept",
                "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
            ))
            .await?
            .into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

fn other(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn api_url(endpoint: &str, params: &[(&str, &str)]) -> String {
    let mut url = format!("{BASE_URL}/api/{endpoint}");
    if !params.is_empty() {
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(params)
            .finish();
        url.push('?');
        url.push_str(&query.replace('+', "%20"));
    }
    url
}

fn series_slug(url: &Url) -> Option<String> {
    let base = Url::parse(BASE_URL).ok()?;
    let mut segments = url.path_segments()?;
    if url.host_str() != base.host_str() || segments.next()? != "seri" {
        return None;
    }
    let slug = percent_decode_str(segments.next()?).decode_utf8_lossy();
    (!slug.trim().is_empty()).then(|| slug.into_owned())
}

fn memo_string(memo: &Map<String, Value>, key: &str) -> Option<String> {
    match memo.get(key)? {
        Value::String(value) => Some(value.clone()),
        Value::Array(_) | Value::Object(_) => None,
        value @ (Value::Null | Value::Bool(_) | Value::Number(_)) => Some(value.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_query_uses_okhttp_component_encoding_and_preserves_order() {
        assert_eq!(
            api_url(
                "series",
                &[("search", "a + ş"), ("includeGenres", "one,two")]
            ),
            format!("{BASE_URL}/api/series?search=a%20%2B%20%C5%9F&includeGenres=one%2Ctwo")
        );
    }

    #[test]
    fn series_links_accept_chapter_suffix_on_the_same_host() {
        let url = Url::parse(&format!("{BASE_URL}/seri/%C5%9Fehir/bolum/1")).unwrap();
        assert_eq!(series_slug(&url).as_deref(), Some("şehir"));
        let other = Url::parse("https://example.org/seri/something").unwrap();
        assert_eq!(series_slug(&other), None);
    }
}
