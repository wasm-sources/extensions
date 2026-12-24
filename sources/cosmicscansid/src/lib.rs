#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::markdown::escape_markdown;
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://04.cosmicscans.to";
const API_URL: &str = "https://cdncid.csmcscns.id/v1/manga";
const IMAGE_ENDPOINT: &str = "https://cdncid.csmcscns.id/v1/manga/img/r";
const SOURCE_ID: i64 = 6_559_481_336_553_833_282;
const PAGE_SIZE: i32 = 24;

const ORDERS: &[(&str, &str)] = &[
    ("Popular", "popular"),
    ("Update", "update"),
    ("A–Z", "az"),
    ("Z–A", "za"),
    ("Baru Ditambahkan", "added"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
    ("Dropped", "Dropped"),
];
const TYPES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Webtoon", "Webtoon"),
];
const PROJECTS: &[(&str, &str)] = &[("Semua", ""), ("Project Only", "true")];

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Cultivation", "cultivation"),
    ("Delinquent", "delinquent"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Martial Arts", "martial-arts"),
    ("Murim", "murim"),
    ("Mystery", "mystery"),
    ("Psychological", "psychological"),
    ("Reincarnation", "reincarnation"),
    ("Returner", "returner"),
    ("Revenge", "revenge"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("System", "system"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static NEXT_CURSOR: LazyLock<Mutex<Option<(String, String)>>> = LazyLock::new(|| Mutex::new(None));

#[derive(Deserialize)]
struct MangaListResponse {
    data: Vec<MangaDto>,
    cursor: Option<CursorDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorDto {
    has_next: bool,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct MangaDetailResponse {
    data: MangaDetailDto,
}

#[derive(Deserialize)]
struct ReadingPageResponse {
    data: ReadingPageDto,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    slug: String,
    cover: Option<String>,
    status: Option<String>,
    r#type: Option<String>,
    genres: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct MangaDetailDto {
    title: String,
    cover: Option<String>,
    sinopsis: Option<String>,
    r#type: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    genre: Option<Vec<String>>,
    status: Option<String>,
    rating: Option<String>,
    published: Option<String>,
    serialization: Option<String>,
    chapters: Option<Vec<ChapterDto>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    slug: String,
    chapter_num: String,
    time: Option<String>,
    #[serde(rename = "redirect_link")]
    redirect_link: Option<String>,
}

#[derive(Deserialize)]
struct ReadingPageDto {
    page_count: Option<i32>,
    #[serde(rename = "redirect_link")]
    redirect_link: Option<String>,
}

pub struct CosmicScansID {
    info: SourceInfo,
    net: Net,
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed" | "complete") => 2,
        Some("hiatus" | "on hiatus" | "on-hold" | "on hold") => 6,
        Some("dropped") => 5,
        _ => 0,
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return 0;
    };
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn join_genres(genres: Option<&Vec<String>>) -> Option<String> {
    genres
        .filter(|genres| !genres.is_empty())
        .map(|genres| genres.join(", "))
}

const DESCRIPTION_SEPARATOR: &str = "---";

fn rating_stars(rating: f64) -> String {
    let halves = (0..=10_u8)
        .find(|step| f64::from(*step) >= rating - 0.5)
        .unwrap_or(10);
    let full = usize::from(halves / 2);
    let half = usize::from(halves % 2);
    let empty = 5 - usize::from(halves.div_ceil(2));
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

fn rating_text(rating: f64) -> String {
    let number = format!("{rating:.2}");
    let trimmed = number.trim_end_matches('0').trim_end_matches('.');
    format!("{} {trimmed}", rating_stars(rating))
}

fn build_description(
    rating: Option<f64>,
    facts: &[Option<&str>],
    synopsis: Option<&str>,
) -> Option<String> {
    let facts_line = facts
        .iter()
        .flatten()
        .map(|fact| fact.trim())
        .filter(|fact| !fact.is_empty())
        .map(escape_markdown)
        .collect::<Vec<_>>()
        .join(" · ");
    let head = match (
        rating.filter(|value| value.is_finite()),
        facts_line.is_empty(),
    ) {
        (Some(rating), false) => Some(format!("{}\n{facts_line}", rating_text(rating))),
        (Some(rating), true) => Some(rating_text(rating)),
        (None, false) => Some(facts_line),
        (None, true) => None,
    };
    let synopsis = synopsis
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(escape_markdown);
    let mut kept: Vec<String> = Vec::new();
    for section in [head, Some(DESCRIPTION_SEPARATOR.to_owned()), synopsis]
        .into_iter()
        .flatten()
    {
        if section != DESCRIPTION_SEPARATOR
            || kept
                .last()
                .is_some_and(|last| last != DESCRIPTION_SEPARATOR)
        {
            kept.push(section);
        }
    }
    if kept
        .last()
        .is_some_and(|last| last == DESCRIPTION_SEPARATOR)
    {
        kept.pop();
    }
    let text = kept.join("\n\n");
    (!text.is_empty()).then_some(text)
}

fn slug_of(url: &str) -> String {
    url.trim_start_matches("/manga/")
        .trim_start_matches("/series/")
        .trim_end_matches('/')
        .to_owned()
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/series/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            genre: join_genres(self.genres.as_ref()),
            status: status_code(self.status.as_deref()),
            description: build_description(None, &[self.r#type.as_deref()], None),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl MangaDetailDto {
    fn to_smanga(&self, slug: &str) -> SManga {
        let rating = self
            .rating
            .as_deref()
            .and_then(|value| value.parse::<f64>().ok());
        SManga {
            url: format!("/series/{slug}"),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            description: build_description(
                rating,
                &[
                    self.r#type.as_deref(),
                    self.published.as_deref(),
                    self.serialization.as_deref(),
                ],
                self.sinopsis.as_deref(),
            ),
            genre: join_genres(self.genre.as_ref()),
            author: self.author.clone(),
            artist: self.artist.clone(),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("/chapter/{}", self.slug),
            name: format!("Chapter {}", self.chapter_num),
            chapter_number: -1.0,
            date_upload: parse_instant(self.time.as_deref()),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Default)]
struct FilterState {
    order: usize,
    status: usize,
    kind: usize,
    project: usize,
    genres: Vec<bool>,
}

impl FilterState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            genres: vec![false; GENRES.len()],
            ..Self::default()
        };
        for change in changes {
            match change.position {
                0 => state.order = select_index(change),
                1 => state.status = select_index(change),
                2 => state.kind = select_index(change),
                3 => state.project = select_index(change),
                4 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && inner.check_box_state == Some(true)
                        && let Ok(index) = usize::try_from(inner.position)
                        && let Some(slot) = state.genres.get_mut(index)
                    {
                        *slot = true;
                    }
                }
                _ => {}
            }
        }
        state
    }

    fn value(options: &[(&str, &str)], index: usize) -> String {
        options
            .get(index)
            .map_or_else(String::new, |(_, value)| (*value).to_owned())
    }

    fn checked_genres(&self) -> Vec<&'static str> {
        GENRES
            .iter()
            .zip(&self.genres)
            .filter(|(_, checked)| **checked)
            .map(|((_, slug), _)| *slug)
            .collect()
    }

    fn search_key(&self) -> String {
        [
            Self::value(ORDERS, self.order),
            Self::value(STATUSES, self.status),
            Self::value(TYPES, self.kind),
            Self::value(PROJECTS, self.project),
            self.checked_genres().join(","),
        ]
        .join(":")
    }

    fn params(&self) -> Vec<(&'static str, String)> {
        let mut params = Vec::new();
        for (name, value) in [
            ("order_by", Self::value(ORDERS, self.order)),
            ("release_status", Self::value(STATUSES, self.status)),
            ("type_manga", Self::value(TYPES, self.kind)),
            ("is_project", Self::value(PROJECTS, self.project)),
        ] {
            if !value.is_empty() {
                params.push((name, value));
            }
        }
        for slug in self.checked_genres() {
            params.push(("genres_slug", slug.to_owned()));
        }
        params
    }
}

fn select_index(change: &FilterChange) -> usize {
    change
        .select_state
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

impl CosmicScansID {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "CosmicScans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("CosmicScans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("api: {error}")))
    }

    fn api_url(path: &str, params: &[(&str, String)]) -> String {
        let mut url = format!("{API_URL}/{path}");
        for (index, (key, value)) in params.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            let (key, value) = (*key, value);
            url.push_str(&encode_query(key));
            url.push('=');
            url.push_str(&encode_query(value));
        }
        url
    }

    fn stored_cursor(key: &str) -> Option<String> {
        NEXT_CURSOR
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .filter(|(stored, _)| stored == key)
            .map(|(_, cursor)| cursor)
    }

    fn store_cursor(cursor: Option<(String, String)>) {
        if let Ok(mut guard) = NEXT_CURSOR.lock() {
            *guard = cursor;
        }
    }

    async fn browse(
        &self,
        key: &str,
        page: i32,
        params: Vec<(&'static str, String)>,
    ) -> Result<MangasPage, SourceError> {
        let mut merged: Vec<(&str, String)> = vec![("limit", PAGE_SIZE.to_string())];
        merged.extend(params);
        let mut params = merged;
        if page > 1 {
            let Some(cursor) = Self::stored_cursor(key) else {
                return Ok(MangasPage::default());
            };
            params.push(("after", cursor));
        }
        let url = Self::api_url("filter", &params);
        let result: MangaListResponse = self.read(&url).await?;
        Self::store_cursor(
            result
                .cursor
                .as_ref()
                .and_then(|cursor| cursor.next_cursor.clone())
                .map(|cursor| (key.to_owned(), cursor)),
        );
        Ok(MangasPage {
            mangas: result.data.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: result.cursor.as_ref().is_some_and(|cursor| cursor.has_next),
        })
    }

    fn build_filters() -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Urutkan".to_owned(),
                values: ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Tipe".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Project".to_owned(),
                values: PROJECTS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genre".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ]
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if !matches!(segments.first(), Some(&"series" | &"manga")) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/series/{slug}"),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        };
        Ok(Some(
            self.manga_update(manga, Vec::new(), true, false)
                .await?
                .manga,
        ))
    }
}

#[async_trait]
impl Source for CosmicScansID {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Self::build_filters())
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
        self.browse("popular", page, vec![("order_by", "popular".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse("update", page, vec![("order_by", "update".to_owned())])
            .await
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
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let url = Self::api_url(
                "search",
                &[("limit", "48".to_owned()), ("q", query.to_owned())],
            );
            let result: MangaListResponse = self.read(&url).await?;
            return Ok(MangasPage {
                mangas: result.data.iter().map(MangaDto::to_smanga).collect(),
                has_next_page: false,
            });
        }
        let state = FilterState::from_changes(filters);
        self.browse(&state.search_key(), page, state.params()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url);
        let url = Self::api_url(&format!("mangaDetail/{slug}"), &[]);
        let response: MangaDetailResponse = self.read(&url).await?;
        let chapters = response.data.chapters.as_ref().map_or_default(|chapters| {
            chapters
                .iter()
                .filter(|chapter| {
                    chapter
                        .redirect_link
                        .as_deref()
                        .is_none_or(|link| link.trim().is_empty())
                })
                .map(ChapterDto::to_schapter)
                .collect()
        });
        Ok(MangaUpdate {
            manga: response.data.to_smanga(&slug),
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| {
                    let slug = chapter.url.rsplit('/').next().unwrap_or(&chapter.url);
                    Some(format!("{BASE_URL}/chapter/{slug}"))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter.url.rsplit('/').next().unwrap_or(&chapter.url);
        let url = Self::api_url(&format!("readingPage/{slug}"), &[]);
        let response: ReadingPageResponse = self.read(&url).await?;
        if response
            .data
            .redirect_link
            .as_deref()
            .is_some_and(|link| !link.trim().is_empty())
        {
            return Ok(Vec::new());
        }
        let count = response
            .data
            .page_count
            .ok_or_else(|| error("missing page count"))?;
        Ok((0..count)
            .map(|index| Page {
                index,
                url: String::new(),
                image_url: Some(format!("{IMAGE_ENDPOINT}#{slug}:{index}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| error("missing image url"))
    }

    async fn fetch_image(
        &self,
        _page: &Page,
        _progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        Err(SourceError::Unsupported)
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
    fn builds_search_urls_in_kotlin_order() {
        assert_eq!(
            CosmicScansID::api_url(
                "search",
                &[("limit", "48".to_owned()), ("q", "love".to_owned())]
            ),
            "https://cdncid.csmcscns.id/v1/manga/search?limit=48&q=love"
        );
    }

    #[test]
    fn maps_api_statuses() {
        assert_eq!(status_code(Some("Ongoing")), 1);
        assert_eq!(status_code(Some("complete")), 2);
        assert_eq!(status_code(Some("on hold")), 6);
        assert_eq!(status_code(Some("Dropped")), 5);
        assert_eq!(status_code(Some("?")), 0);
        assert_eq!(status_code(None), 0);
    }

    #[test]
    fn trims_legacy_and_current_manga_urls() {
        assert_eq!(slug_of("/series/abc"), "abc");
        assert_eq!(slug_of("/manga/abc/"), "abc");
        assert_eq!(slug_of("abc"), "abc");
    }

    #[test]
    fn parses_instants() {
        assert_eq!(
            parse_instant(Some("2026-12-05T20:32:02.082Z")),
            1_796_502_722_082
        );
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("")), 0);
        assert_eq!(parse_instant(Some("nope")), 0);
    }

    #[test]
    fn joins_genres_with_commas() {
        assert_eq!(
            join_genres(Some(&vec!["Comedy".to_owned(), "Ecchi".to_owned()])).as_deref(),
            Some("Comedy, Ecchi")
        );
        assert_eq!(join_genres(Some(&Vec::new())), None);
        assert_eq!(join_genres(None), None);
    }

    #[test]
    fn collects_checked_genres_and_filter_params() {
        let filters = vec![
            FilterChange {
                position: 0,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let state = FilterState::from_changes(&filters);
        assert_eq!(state.checked_genres(), vec!["action"]);
        assert_eq!(
            state.params(),
            vec![
                ("order_by", "az".to_owned()),
                ("genres_slug", "action".to_owned())
            ]
        );
        assert_eq!(state.search_key(), "az::::action");
    }
}
