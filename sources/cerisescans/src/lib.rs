#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://loverstoon.net";
const SOURCE_ID: i64 = 6_986_357_795_598_884_919;
const PAGE_SIZE: i32 = 50;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;
const STATUS_DROPPED: i32 = 7;

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

const GENRES: &[&str] = &[
    "Ação",
    "Adulto",
    "Apocalíptico",
    "Artes Marciais",
    "Aventura",
    "BL",
    "Comédia",
    "Drama",
    "Escolar",
    "Esportes",
    "Fantasia",
    "Ficção Científica",
    "Gore",
    "Harem",
    "Harém",
    "Histórico",
    "Horror",
    "Isekai",
    "Josei",
    "Magia",
    "Mistério",
    "Psicológico",
    "Reencarnação",
    "Regressão",
    "Romance",
    "Sci-fi",
    "Seinen",
    "Shoujo",
    "Shounen",
    "Slice of Life",
    "Smut",
    "Sobrenatural",
    "Suspense",
    "Tragédia",
    "Vida Escolar",
    "Vingança",
    "Webtoon",
    "Yaoi",
    "Yuri",
];

const STATUSES: &[(&str, &str)] = &[
    ("Em Andamento", "ongoing"),
    ("Finalizado", "completed"),
    ("Hiato", "hiatus"),
    ("Dropado", "dropped"),
    ("Inativo", "inactive"),
    ("Cancelado", "cancelled"),
];

static MANGA_FRAGMENT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/(?:comic|obra)/([^/?]+)").ok());

pub struct CeriseScan {
    info: SourceInfo,
    net: Net,
}

impl CeriseScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Cerise Scan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Cerise Scan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(format!("{BASE_URL}/#/library")),
            },
            net,
        }
    }

    async fn get_comic_list(
        &self,
        page: i32,
        sort: Option<&str>,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = comics_url(page, sort, query, filters);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let list: ComicListDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid comic list JSON: {error}")))?;
        Ok(MangasPage {
            mangas: list.data.iter().map(ComicDto::to_smanga).collect(),
            has_next_page: page < list.total_pages,
        })
    }

    async fn get_comic(&self, slug_or_id: &str) -> Result<ComicDto, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/comics"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(slug_or_id);
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid comic JSON: {error}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(fragment) = url.fragment() else {
            return Ok(None);
        };
        let Some(slug) = MANGA_FRAGMENT_RE
            .as_ref()
            .and_then(|regex| regex.captures(fragment))
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str().to_owned())
        else {
            return Ok(None);
        };
        Ok(Some(self.get_comic(&slug).await?.to_smanga()))
    }
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn comics_url(page: i32, sort: Option<&str>, query: &str, filters: &[FilterChange]) -> String {
    let mut url = format!("{BASE_URL}/api/comics?page={page}&limit={PAGE_SIZE}");
    if let Some(sort) = sort {
        url.push_str("&sort=");
        url.push_str(&encode_query(sort));
    }
    if !query.trim().is_empty() {
        url.push_str("&search=");
        url.push_str(&encode_query(query));
    }
    let statuses: Vec<&str> = STATUSES.iter().map(|(_, value)| *value).collect();
    push_select(&mut url, filters, 0, "genre", GENRES);
    push_select(&mut url, filters, 1, "status", &statuses);
    url
}

fn push_select(
    url: &mut String,
    filters: &[FilterChange],
    position: i32,
    parameter: &str,
    values: &[&str],
) {
    let selected = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state > 0)
        .and_then(|state| values.get(state - 1));
    if let Some(value) = selected {
        url.push('&');
        url.push_str(parameter);
        url.push('=');
        url.push_str(&encode_query(value));
    }
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn manga_slug(url: &str) -> String {
    let without_prefix = url.strip_prefix("/manga/").unwrap_or(url);
    without_prefix
        .strip_suffix('/')
        .unwrap_or(without_prefix)
        .to_owned()
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn resolve(path: &str) -> Option<String> {
    Url::parse(BASE_URL).ok()?.join(path).ok().map(String::from)
}

#[derive(Deserialize)]
struct ComicListDto {
    data: Vec<ComicDto>,
    #[serde(rename = "totalPages")]
    total_pages: i32,
}

#[derive(Deserialize)]
struct ComicDto {
    slug: String,
    title: String,
    #[serde(rename = "coverImage")]
    cover_image: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    genres: Option<Vec<String>>,
    status: Option<String>,
    #[serde(rename = "lastChapters")]
    last_chapters: Vec<ChapterDto>,
}

impl ComicDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.as_deref().and_then(resolve),
            artist: self.artist.clone(),
            author: self.author.clone(),
            description: self.description.clone(),
            genre: None,
            genres: self.genres.clone().unwrap_or_default(),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        Some("dropped") => STATUS_DROPPED,
        _ => STATUS_UNKNOWN,
    }
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    number: String,
    title: String,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self) -> Result<SChapter, SourceError> {
        let fallback_number = self.number.strip_suffix(".0").unwrap_or(&self.number);
        let name = if self.title.trim().is_empty() {
            format!("Capítulo {fallback_number}")
        } else {
            self.title.clone()
        };
        let chapter_number = self
            .number
            .parse::<f32>()
            .map_err(|error| SourceError::Other(format!("invalid chapter number: {error}")))?;
        let number = self
            .number
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(ext_common::metadata::chapter_number_string);
        Ok(SChapter {
            url: self.id.clone(),
            name,
            chapter_number,
            number,
            scanlator: None,
            date_upload: parse_instant(self.created_at.as_deref()),
            memo: Map::new(),
            ..Default::default()
        })
    }
}

#[async_trait]
impl Source for CeriseScan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Gênero".to_owned(),
                values: std::iter::once("Todos".to_owned())
                    .chain(GENRES.iter().map(|name| (*name).to_owned()))
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: std::iter::once("Todos".to_owned())
                    .chain(STATUSES.iter().map(|(label, _)| (*label).to_owned()))
                    .collect(),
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
        self.get_comic_list(page, Some("views"), "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_comic_list(page, Some("recent"), "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.get_comic_list(page, None, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = self.get_comic(&manga_slug(&manga.url)).await?;
        let chapters = comic
            .last_chapters
            .iter()
            .map(ChapterDto::to_schapter)
            .collect::<Result<Vec<_>, _>>()?;
        let mut updated = comic.to_smanga();
        updated.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/#/comic/{}", manga_slug(&manga.url)));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/#/read/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!(
            "{BASE_URL}/api/chapter-images?chapterId={}",
            encode_query(&chapter.url)
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let paths: Vec<String> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid page list JSON: {error}")))?;
        paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let image_url = resolve(path)
                    .ok_or_else(|| SourceError::Other(format!("invalid image url: {path}")))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_madara_urls_become_slugs() {
        assert_eq!(manga_slug("/manga/some-comic/"), "some-comic");
        assert_eq!(manga_slug("/manga/some-comic"), "some-comic");
        assert_eq!(manga_slug("some-comic"), "some-comic");
        assert_eq!(manga_slug("/zzzz-missing"), "/zzzz-missing");
    }

    #[test]
    fn fragment_extracts_the_slug() {
        let captures = MANGA_FRAGMENT_RE
            .as_ref()
            .unwrap()
            .captures("/comic/uma-obra")
            .unwrap();
        assert_eq!(captures.get(1).unwrap().as_str(), "uma-obra");
        let captures = MANGA_FRAGMENT_RE
            .as_ref()
            .unwrap()
            .captures("/obra/outra?x=1")
            .unwrap();
        assert_eq!(captures.get(1).unwrap().as_str(), "outra");
        assert!(
            MANGA_FRAGMENT_RE
                .as_ref()
                .unwrap()
                .captures("/reader/123")
                .is_none()
        );
    }

    #[test]
    fn search_urls_use_okhttp_query_encoding() {
        assert_eq!(
            comics_url(1, Some("views"), "", &[]),
            "https://loverstoon.net/api/comics?page=1&limit=50&sort=views"
        );
        assert_eq!(
            comics_url(2, None, "love", &[]),
            "https://loverstoon.net/api/comics?page=2&limit=50&search=love"
        );
        assert_eq!(
            comics_url(
                1,
                None,
                "",
                &[FilterChange {
                    position: 0,
                    select_state: Some(30),
                    ..FilterChange::default()
                }]
            ),
            "https://loverstoon.net/api/comics?page=1&limit=50&genre=Slice%20of%20Life"
        );
    }

    #[test]
    fn chapter_names_fall_back_to_the_number() {
        let chapter = ChapterDto {
            id: "1_ch_1".to_owned(),
            number: "12.0".to_owned(),
            title: "  ".to_owned(),
            created_at: None,
        };
        let parsed = chapter.to_schapter().unwrap();
        assert_eq!(parsed.name, "Capítulo 12");
        assert!((parsed.chapter_number - 12.0).abs() < f32::EPSILON);
        assert_eq!(parsed.date_upload, 0);
    }

    #[test]
    fn iso_instants_are_milliseconds() {
        assert_eq!(parse_instant(Some("1970-01-01T00:00:01Z")), 1000);
        assert_eq!(
            parse_instant(Some("2026-12-04T19:50:08.167Z")),
            1_796_413_808_167
        );
        assert_eq!(parse_instant(Some("nope")), 0);
        assert_eq!(parse_instant(None), 0);
    }
}
