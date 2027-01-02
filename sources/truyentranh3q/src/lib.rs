mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::parse::{
    breadcrumb_series_path, is_series_path, parse_chapter_form, parse_genres, parse_listing,
    parse_manga_update,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://truyentranh3q.org";
const SOURCE_ID: i64 = 8_738_237_169_240_254_245;

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tất cả", "0"),
    ("Đang tiến hành", "1"),
    ("Hoàn thành", "2"),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Ngày đăng giảm dần", "0"),
    ("Ngày đăng tăng dần", "1"),
    ("Ngày cập nhật giảm dần", "2"),
    ("Ngày cập nhật tăng dần", "3"),
    ("Lượt xem giảm dần", "4"),
    ("Lượt xem tăng dần", "5"),
];

#[derive(Deserialize)]
struct PagesDto {
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
struct ImageDto {
    link: String,
}

pub struct TruyenTranh3Q {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

#[must_use]
pub fn create(net: Net, _clock: Clock) -> TruyenTranh3Q {
    TruyenTranh3Q {
        info: SourceInfo {
            id: SOURCE_ID,
            name: "TruyenTranh3Q".to_owned(),
            lang: "vi".to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: "TruyenTranh3Q (VI)".to_owned(),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        },
        net,
        rate: RateLimit::default(),
        genres: Mutex::new(None),
    }
}

impl TruyenTranh3Q {
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(3, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn fetch_html(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((response.text(), base))
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let cached = self.genres.lock().await.clone();
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let (html, _) = self.fetch_html(&format!("{BASE_URL}/")).await?;
        let genres = parse_genres(&html)?;
        *self.genres.lock().await = Some(genres.clone());
        Ok(genres)
    }

    fn build_filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
        let mut filters = Vec::new();
        if let Some(list) = genres
            && !list.is_empty()
        {
            let mut values = Vec::with_capacity(list.len() + 1);
            values.push("Tất cả".to_owned());
            values.extend(list.iter().map(|(name, _)| name.clone()));
            filters.push(Filter::Select {
                name: "Thể loại truyện".to_owned(),
                values,
                default: 0,
            });
        }
        filters.push(Filter::Select {
            name: "Tình trạng".to_owned(),
            values: STATUS_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        });
        filters.push(Filter::Select {
            name: "Sắp xếp".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        });
        if genres.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            });
        }
        filters
    }

    async fn advanced(
        &self,
        page: i32,
        category: &str,
        status: &str,
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = site_url(
            &["tim-kiem-nang-cao"],
            &[
                ("category", category.to_owned()),
                ("notcategory", String::new()),
                ("status", status.to_owned()),
                ("minchapter", "0".to_owned()),
                ("sort", sort.to_owned()),
                ("page", page.to_string()),
            ],
        )?;
        let (html, base) = self.fetch_html(url.as_str()).await?;
        parse_listing(&html, &base)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_owned));
        if url.host_str() != base_host.as_deref() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let path = if segments.len() == 1 && is_series_path(url.path()) {
            Some(url.path().to_owned())
        } else {
            let (html, base) = self.fetch_html(url.as_str()).await?;
            breadcrumb_series_path(&html, &base)?
        };
        let Some(path) = path else {
            return Ok(None);
        };
        let (html, base) = self.fetch_html(&format!("{BASE_URL}{path}")).await?;
        let (manga, _) = parse_manga_update(&html, &base, &path)?;
        Ok(Some(manga))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/")))
            .await?;
        let content_type = response
            .header("content-type")
            .unwrap_or("image/jpeg")
            .to_owned();
        Ok(Fetched {
            content_type,
            body: response.body,
        })
    }
}

#[async_trait]
impl Source for TruyenTranh3Q {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.genres.lock().await.clone();
        if let Some(genres) = cached {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let initial = Self::build_filters(None);
        let _preload = self.load_genres().await;
        Ok(initial)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.advanced(page, "", "0", "4").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.advanced(page, "", "0", "0").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let url = site_url(
                &["tim-kiem"],
                &[("q", query.to_owned()), ("page", page.to_string())],
            )?;
            let (html, base) = self.fetch_html(url.as_str()).await?;
            return parse_listing(&html, &base);
        }
        let genres = self.load_genres().await.unwrap_or_default();
        let offset = i32::from(!genres.is_empty());
        let category = if genres.is_empty() {
            ""
        } else {
            filters
                .iter()
                .rev()
                .find(|change| change.position == 0)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| genres.get(index))
                .map_or("", |(_, id)| id.as_str())
        };
        let status = selected(filters, offset, STATUS_OPTIONS);
        let sort = selected(filters, offset + 1, SORT_OPTIONS);
        self.advanced(page, category, status, sort).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (html, base) = self.fetch_html(&format!("{BASE_URL}{}", manga.url)).await?;
        let (updated, chapters) = parse_manga_update(&html, &base, &manga.url)?;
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
        let manga_url = manga.map(|item| format!("{BASE_URL}{}", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let (html, _) = self.fetch_html(&chapter_url).await?;
        let (token, id) = parse_chapter_form(&html)?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("_token", &token)
            .append_pair("id", &id)
            .finish();
        let response = self
            .send(
                Request::post(format!("{BASE_URL}/changeServer"), body.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("Referer", &chapter_url)
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?;
        let dto: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse pages: {error}")))?;
        Ok(dto
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.link),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn site_url(segments: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    if let Ok(mut path) = url.path_segments_mut() {
        path.clear();
        for segment in segments {
            path.push(segment);
        }
    }
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
    }
    Ok(url)
}

fn selected<'a>(filters: &[FilterChange], position: i32, options: &[(&str, &'a str)]) -> &'a str {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options
        .get(index)
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}
