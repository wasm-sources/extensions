#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://raw.senmanga.com";
const API_URL: &str = "https://raw.senmanga.com/api";
const SOURCE_ID: i64 = 7_715_542_271_185_249_444;

const TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "Manga"),
    ("Manhua", "Manhua"),
    ("Manhwa", "Manhwa"),
];

const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
];

const ORDERS: &[(&str, &str)] = &[
    ("Default", ""),
    ("A-Z", "A-Z"),
    ("Z-A", "Z-A"),
    ("Update", "Update"),
    ("Added", "Added"),
    ("Popular", "Popular"),
    ("Rating", "Rating"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryResponse {
    #[serde(default)]
    current_page: Option<i32>,
    #[serde(default)]
    total_pages: Option<i32>,
    #[serde(default)]
    series: Vec<SeriesDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeResponse {
    #[serde(default)]
    series: Vec<SeriesDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesDto {
    title: String,
    slug: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    genre: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    chapter_list: Option<Vec<ChapterDto>>,
}

impl SeriesDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            url: self.slug.clone(),
            thumbnail_url: self.cover.clone(),
            description: self.description.clone(),
            genre: self.genre.clone(),
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    title: String,
    url: String,
    #[serde(default)]
    datetime: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadResponse {
    #[serde(default)]
    pages: Vec<String>,
}

pub struct SenManga {
    info: SourceInfo,
    net: Net,
}

impl SenManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Sen Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Sen Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn xhr(url: String) -> Request {
        Request::get(url).header("X-Requested-With", "XMLHttpRequest")
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Self::xhr(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse json: {error}")))
    }

    fn directory_page(response: &DirectoryResponse) -> MangasPage {
        let mangas = response.series.iter().map(SeriesDto::to_smanga).collect();
        let has_next_page = response.current_page.unwrap_or(1) < response.total_pages.unwrap_or(1);
        MangasPage {
            mangas,
            has_next_page,
        }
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

fn selection(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return 0;
    };
    let status = status.to_lowercase();
    if status.contains("ongoing") {
        1
    } else if status.contains("complete") {
        2
    } else if status.contains("hiatus") {
        6
    } else if status.contains("dropped") {
        5
    } else {
        0
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    DateTime::parse_from_rfc3339(raw).map_or(0, |datetime| datetime.timestamp_millis())
}

fn chapter_url(manga_slug: &str, chapter_slug: &str) -> String {
    format!("{manga_slug}/{chapter_slug}")
}

#[async_trait]
impl Source for SenManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Order".to_owned(),
                values: ORDERS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 0,
            },
        ])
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
        let url = format!("{API_URL}/directory?order=Popular&page={page}");
        let response: DirectoryResponse = self.json(url).await?;
        Ok(Self::directory_page(&response))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response: HomeResponse = self.json(format!("{API_URL}/home")).await?;
        Ok(MangasPage {
            mangas: response.series.iter().map(SeriesDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let raw = format!("{API_URL}/directory");
        let mut url = Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid url {raw}: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("s", query);
            }
            let type_value = TYPES
                .get(selection(filters, 0))
                .map_or("", |(_, value)| *value);
            let status_value = STATUSES
                .get(selection(filters, 1))
                .map_or("", |(_, value)| *value);
            let order_value = ORDERS
                .get(selection(filters, 2))
                .map_or("", |(_, value)| *value);
            pairs
                .append_pair("type", type_value)
                .append_pair("status", status_value)
                .append_pair("order", order_value);
        }
        let response: DirectoryResponse = self.json(url.to_string()).await?;
        Ok(Self::directory_page(&response))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data: SeriesDto = self.json(format!("{API_URL}/manga/{}", manga.url)).await?;
        let manga_slug = data.slug.clone();
        let chapters = data.chapter_list.as_ref().map_or_default(|list| {
            list.iter()
                .map(|chapter| SChapter {
                    url: chapter_url(&manga_slug, &chapter.url),
                    name: chapter.title.clone(),
                    date_upload: parse_instant(chapter.datetime.as_deref()),
                    ..SChapter::default()
                })
                .collect()
        });
        let mut details = data.to_smanga();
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(chapter_web_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: ReadResponse = self.json(format!("{API_URL}/read/{}", chapter.url)).await?;
        Ok(data
            .pages
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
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

fn chapter_web_url(chapter: &SChapter) -> String {
    let manga_slug = chapter.url.split('/').next().unwrap_or_default();
    let chapter_slug = chapter.url.split_once('/').map_or("", |(_, slug)| slug);
    format!("{BASE_URL}/manga/{manga_slug}/chapter-{chapter_slug}/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_urls_join_the_series_and_chapter_slugs() {
        assert_eq!(
            chapter_url("tensei-shitara", "39.5.440956"),
            "tensei-shitara/39.5.440956"
        );
        let chapter = SChapter {
            url: "tensei-shitara/39.5.440956".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_web_url(&chapter),
            "https://raw.senmanga.com/manga/tensei-shitara/chapter-39.5.440956/"
        );
    }

    #[test]
    fn datetimes_are_parsed_as_instants() {
        assert_eq!(
            parse_instant(Some("2026-12-04T15:23:00Z")),
            1_796_397_780_000
        );
        assert_eq!(parse_instant(Some("2026-01-15T10:59:00")), 0);
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("yesterday")), 0);
    }

    #[test]
    fn statuses_are_read_ignoring_case() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("completed")), 2);
        assert_eq!(parse_status(Some("On Hiatus")), 6);
        assert_eq!(parse_status(Some("Dropped")), 5);
        assert_eq!(parse_status(Some("Unknown")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn directory_pages_decide_the_next_page() {
        let response = DirectoryResponse {
            current_page: Some(2),
            total_pages: Some(5),
            series: Vec::new(),
        };
        assert!(SenManga::directory_page(&response).has_next_page);
        let last = DirectoryResponse {
            current_page: Some(5),
            total_pages: Some(5),
            series: Vec::new(),
        };
        assert!(!SenManga::directory_page(&last).has_next_page);
    }
}
