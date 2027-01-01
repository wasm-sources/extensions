use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangatuk.com";
const API_URL: &str = "https://api.mangatuk.com/api";
const SOURCE_ID: i64 = 6_924_751_245_735_287_034;
const PAGE_SIZE: i32 = 30;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

const SORTS: &[(&str, &str)] = &[
    ("الأكثر شعبية", "popular"),
    ("الرائج", "trending"),
    ("آخر التحديثات", "latest_updates"),
    ("الأحدث", "latest"),
    ("أبجدي", "alphabetical"),
    ("التقييم", "rating"),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("الكل", None),
    ("مستمر", Some("ongoing")),
    ("مكتمل", Some("completed")),
    ("متوقف", Some("hiatus")),
    ("ملغي", Some("cancelled")),
];

pub struct MangaTuk {
    info: SourceInfo,
    net: Net,
}

impl MangaTuk {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaTuk".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaTuk ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse json: {error}")))
    }

    fn search_url(page: i32, query: &str, sort: &str, status: Option<&str>) -> String {
        let mut url = format!("{API_URL}/catalog/search?");
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("q", query.to_owned()));
        }
        params.push(("sort", sort.to_owned()));
        if let Some(status) = status {
            params.push(("status", status.to_owned()));
        }
        params.push(("limit", PAGE_SIZE.to_string()));
        params.push(("offset", ((page - 1) * PAGE_SIZE).to_string()));
        for (index, (key, value)) in params.iter().enumerate() {
            if index > 0 {
                url.push('&');
            }
            let _formatted = write!(url, "{key}={}", encode_query_component(value));
        }
        url
    }

    fn series_url(id: &str) -> String {
        format!("{API_URL}/catalog/series/{id}")
    }

    fn pages_url(id: &str) -> String {
        format!("{API_URL}/catalog/chapters/{id}/pages")
    }

    fn memo_string(memo: &Map<String, Value>, key: &str) -> String {
        memo.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

fn encode_query_component(input: &str) -> String {
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

#[derive(Deserialize)]
struct SeriesListDto {
    data: Vec<SeriesDto>,
    total: i64,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct CoinAccessDto {
    #[serde(default)]
    locked: bool,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    number: String,
    title: Option<String>,
    slug: String,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(rename = "coinAccess")]
    coin_access: Option<CoinAccessDto>,
}

#[derive(Deserialize)]
struct SeriesDto {
    id: String,
    slug: String,
    title: String,
    #[serde(rename = "coverImage")]
    cover_image: Option<String>,
    #[serde(rename = "associatedNames")]
    associated_names: Option<String>,
    description: Option<String>,
    author: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    series_type: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct PageDto {
    #[serde(rename = "imageUrl")]
    image_url: String,
}

fn parse_timestamp(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn series_status(raw: Option<&str>) -> i32 {
    match raw {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn series_memo(slug: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("slug".to_owned(), json!(slug));
    memo
}

fn to_smanga(series: &SeriesDto) -> SManga {
    SManga {
        url: series.id.clone(),
        title: Some(series.title.clone()),
        thumbnail_url: series.cover_image.clone(),
        memo: series_memo(&series.slug),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    }
}

fn to_smanga_details(series: &SeriesDto) -> SManga {
    let mut genres: Vec<&str> = Vec::new();
    if let Some(series_type) = series.series_type.as_deref() {
        genres.push(series_type);
    }
    genres.extend(series.genres.iter().map(|genre| genre.name.as_str()));

    let mut description = series.description.clone().unwrap_or_default();
    if let Some(names) = series
        .associated_names
        .as_deref()
        .filter(|names| !names.is_blank())
    {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("أسماء أخرى:\n");
        description.push_str(names);
    }

    SManga {
        author: series.author.clone(),
        genre: if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        },
        description: if description.is_empty() {
            None
        } else {
            Some(description)
        },
        status: series_status(series.status.as_deref()),
        initialized: true,
        ..to_smanga(series)
    }
}

fn to_schapter(chapter: &ChapterDto, series_slug: &str) -> SChapter {
    let mut name = format!("الفصل {}", chapter.number);
    if let Some(title) = chapter.title.as_deref().filter(|title| !title.is_blank()) {
        name.push_str(" - ");
        name.push_str(title);
    }
    let mut memo = Map::new();
    memo.insert("series".to_owned(), json!(series_slug));
    memo.insert("slug".to_owned(), json!(chapter.slug));
    SChapter {
        url: chapter.id.clone(),
        name,
        chapter_number: chapter.number.parse::<f32>().unwrap_or(-1.0),
        date_upload: parse_timestamp(chapter.published_at.as_deref()),
        memo,
        ..SChapter::default()
    }
}

trait IsBlank {
    fn is_blank(&self) -> bool;
}

impl IsBlank for str {
    fn is_blank(&self) -> bool {
        self.trim().is_empty()
    }
}

fn filters_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "ترتيب حسب".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "الحالة".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

fn select_index(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

#[async_trait]
impl Source for MangaTuk {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters_list())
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
        self.search(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_search(page, "", "latest_updates", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = select_index(filters, 0)
            .and_then(|index| SORTS.get(index))
            .map_or("popular", |(_, value)| *value);
        let status = select_index(filters, 1)
            .and_then(|index| STATUSES.get(index))
            .and_then(|(_, value)| *value);
        self.fetch_search(page, query, sort, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series: SeriesDto = self.get_json(&Self::series_url(&manga.url)).await?;
        let chapters = series
            .chapters
            .iter()
            .rev()
            .filter(|chapter| {
                !chapter
                    .coin_access
                    .as_ref()
                    .is_some_and(|access| access.locked)
            })
            .map(|chapter| to_schapter(chapter, &series.slug))
            .collect();
        Ok(MangaUpdate {
            manga: to_smanga_details(&series),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/series/{}",
                Self::memo_string(&manga.memo, "slug")
            )
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/series/{}/{}",
                    Self::memo_string(&chapter.memo, "series"),
                    Self::memo_string(&chapter.memo, "slug")
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: Vec<PageDto> = self.get_json(&Self::pages_url(&chapter.url)).await?;
        Ok(pages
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

impl MangaTuk {
    async fn fetch_search(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        status: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, sort, status);
        let result: SeriesListDto = self.get_json(&url).await?;
        let mangas = result.data.iter().map(to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: i64::from(page) * i64::from(PAGE_SIZE) < result.total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_keep_the_parameter_order() {
        assert_eq!(
            MangaTuk::search_url(1, "", "popular", None),
            "https://api.mangatuk.com/api/catalog/search?sort=popular&limit=30&offset=0"
        );
        assert_eq!(
            MangaTuk::search_url(2, "love", "popular", Some("ongoing")),
            "https://api.mangatuk.com/api/catalog/search?q=love&sort=popular&status=ongoing&limit=30&offset=30"
        );
    }

    #[test]
    fn chapter_numbers_parse_and_default_to_minus_one() {
        let chapter = ChapterDto {
            id: "1".to_owned(),
            number: "127.5".to_owned(),
            title: None,
            slug: "chapter-127".to_owned(),
            published_at: None,
            coin_access: None,
        };
        assert_eq!(to_schapter(&chapter, "series").chapter_number, 127.5);
        let odd = ChapterDto {
            number: "extra".to_owned(),
            ..chapter
        };
        assert_eq!(to_schapter(&odd, "series").chapter_number, -1.0);
    }

    #[test]
    fn chapter_names_append_the_title_when_present() {
        let chapter = ChapterDto {
            id: "1".to_owned(),
            number: "5".to_owned(),
            title: Some("Prologue".to_owned()),
            slug: "chapter-5".to_owned(),
            published_at: None,
            coin_access: None,
        };
        assert_eq!(to_schapter(&chapter, "series").name, "الفصل 5 - Prologue");
    }

    #[test]
    fn timestamps_parse_rfc3339() {
        assert_eq!(
            parse_timestamp(Some("2026-11-15T12:17:58.890Z")),
            1_794_745_078_890
        );
        assert_eq!(parse_timestamp(None), 0);
    }

    #[test]
    fn statuses_map_to_codes() {
        assert_eq!(series_status(Some("ongoing")), STATUS_ONGOING);
        assert_eq!(series_status(Some("hiatus")), STATUS_ON_HIATUS);
        assert_eq!(series_status(None), STATUS_UNKNOWN);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
