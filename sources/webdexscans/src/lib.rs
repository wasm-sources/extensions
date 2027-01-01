#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://webdexscans.com";
const SOURCE_ID: i64 = 3_534_396_555_218_651_855;
const API_URL: &str = "https://apidb.webdexscans.com/rest/v1";
const API_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJyb2xlIjoiYW5vbiIsImlzcyI6InN1cGFiYXNlIiwiaWF0IjoxNzkyMzI5NzkxLCJleHAiOjE5NTAwMDk3OTF9.ub3n4yzBgZ1madOiy7R_QE5yOLRJISh8-C_wa0Ud8mQ";
const PREF_SHOW_PREMIUM: &str = "pref_show_premium";
const PAGE_SIZE: usize = 24;

const GENRES: &[(&str, &str)] = &[
    ("All Genres", ""),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Isekai", "isekai"),
    ("Martial Arts", "martial-arts"),
    ("Mystery", "mystery"),
    ("Romance", "romance"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Supernatural", "supernatural"),
];
const TYPES: &[(&str, &str)] = &[
    ("All Types", ""),
    ("Manhwa", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Webtoon", "webtoon"),
];
const STATUSES: &[(&str, &str)] = &[
    ("All Status", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];
const SORTS: &[(&str, &str)] = &[
    ("Latest Update", "latest"),
    ("Most Popular", "popular"),
    ("Highest Rating", "rating"),
    ("Alphabetical", "a-z"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static BLOCK_TAG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)</(?:p|div|h[1-6])>").ok());
static TRIM_LINES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[ \t\r]*\n[ \t\r]*").ok());
static MULTI_NEWLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

#[derive(Deserialize)]
struct SearchSeriesDto {
    id: String,
    title: String,
    slug: String,
    cover_url: Option<String>,
    chapters: Option<Vec<LatestChapterDto>>,
}

#[derive(Deserialize)]
struct LatestChapterDto {
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct SeriesInfo {
    id: String,
    slug: String,
    title: String,
    description: Option<String>,
    cover_url: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    status: Option<String>,
    genres: Option<Vec<GenreInfo>>,
}

#[derive(Deserialize)]
struct GenreInfo {
    name: String,
}

#[derive(Deserialize)]
struct ChapterInfo {
    id: String,
    title: Option<String>,
    slug: String,
    chapter_number: Option<f32>,
    created_at: Option<String>,
    #[serde(default)]
    is_premium: bool,
    free_at: Option<String>,
    series: Option<SeriesSlugDto>,
}

#[derive(Deserialize)]
struct SeriesSlugDto {
    slug: String,
}

#[derive(Deserialize)]
struct PageInfo {
    image_url: String,
}

pub struct Webdexscans {
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_premium: Mutex<bool>,
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn absolute_url(base_url: &str, url: &str) -> String {
    if url.starts_with('/') {
        format!("{base_url}{url}")
    } else {
        url.to_owned()
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return 0;
    };
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn latest_timestamp(chapters: Option<&Vec<LatestChapterDto>>) -> i64 {
    chapters
        .and_then(|chapters| chapters.first())
        .and_then(|chapter| chapter.created_at.as_deref())
        .and_then(parse_instant_opt)
        .unwrap_or(i64::MIN)
}

fn parse_instant_opt(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("cancelled") => 5,
        _ => 0,
    }
}

fn clean_description(raw: &str) -> String {
    let Some(block) = BLOCK_TAG.as_ref() else {
        return raw.to_owned();
    };
    let without_blocks = block.replace_all(raw, "\n");
    let fragment = Html::parse_fragment(&without_blocks);
    let text: String = fragment.root_element().text().collect();
    let replaced = text.replace('\u{a0}', " ");
    let Some(trim_lines) = TRIM_LINES.as_ref() else {
        return replaced.trim().to_owned();
    };
    let trimmed = trim_lines.replace_all(&replaced, "\n");
    let Some(multi) = MULTI_NEWLINE.as_ref() else {
        return trimmed.trim().to_owned();
    };
    multi.replace_all(&trimmed, "\n\n").trim().to_owned()
}

fn memo(slug: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
    memo
}

fn memo_text(memo: &Map<String, Value>, key: &str) -> Result<String, SourceError> {
    memo.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| match key {
            "seriesSlug" => error("Chapter missing series slug (try refreshing)"),
            "slug" if memo.contains_key("seriesSlug") => {
                error("Chapter slug missing (try refreshing)")
            }
            _ => error("Series slug missing (try refreshing)"),
        })
}

fn chapter_name(title: Option<&str>, number: Option<f32>, locked: bool) -> String {
    let chapter_name = title
        .filter(|title| !title.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| number.map(|number| format!("Chapter {number}")))
        .unwrap_or_else(|| "Chapter".to_owned());
    if locked {
        format!("🔒 {chapter_name}")
    } else {
        chapter_name
    }
}

impl SearchSeriesDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .as_deref()
                .map(|url| absolute_url(BASE_URL, url)),
            memo: memo(&self.slug),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl SeriesInfo {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .as_deref()
                .map(|url| absolute_url(BASE_URL, url)),
            author: self.author.clone(),
            artist: self.artist.clone(),
            description: self.description.as_deref().map(clean_description),
            status: status_code(self.status.as_deref()),
            genre: self.genres.as_ref().map(|genres| {
                genres
                    .iter()
                    .map(|genre| genre.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            memo: memo(&self.slug),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn update_slug(&self, manga: &mut SManga) {
        if !self.slug.is_empty() {
            manga.memo = memo(&self.slug);
        }
    }
}

impl ChapterInfo {
    fn series_slug(&self) -> Option<&str> {
        self.series.as_ref().map(|series| series.slug.as_str())
    }

    fn is_premium(&self, now: i64) -> bool {
        if !self.is_premium {
            return false;
        }
        let Some(free_at) = self
            .free_at
            .as_deref()
            .map(|value| parse_instant(Some(value)))
        else {
            return true;
        };
        free_at > now
    }

    fn to_schapter(&self, series_slug: &str, locked: bool) -> SChapter {
        let mut chapter_memo = Map::new();
        chapter_memo.insert("slug".to_owned(), Value::String(self.slug.clone()));
        chapter_memo.insert(
            "seriesSlug".to_owned(),
            Value::String(series_slug.to_owned()),
        );
        chapter_memo.insert("isLocked".to_owned(), Value::Bool(locked));
        SChapter {
            url: self.id.clone(),
            name: chapter_name(self.title.as_deref(), self.chapter_number, locked),
            chapter_number: self.chapter_number.unwrap_or(-1.0),
            date_upload: parse_instant(self.created_at.as_deref()),
            scanlator: None,
            memo: chapter_memo,
            ..Default::default()
        }
    }
}

impl Webdexscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Webdex Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Webdex Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            show_premium: Mutex::new(false),
        }
    }

    fn shows_premium(&self) -> bool {
        match self.show_premium.lock() {
            Ok(value) => *value,
            Err(_) => false,
        }
    }

    fn api_url(path: &str, params: &[(&str, String)]) -> String {
        let mut url = format!("{API_URL}/{path}");
        for (index, (key, value)) in params.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            url.push_str(&encode_query(key));
            url.push('=');
            url.push_str(&encode_query(value));
        }
        url
    }

    fn api_request(url: String) -> Request {
        Request::get(url)
            .header("apikey", API_KEY)
            .header("authorization", format!("Bearer {API_KEY}"))
            .header("Accept", "application/json")
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Self::api_request(url.to_owned()))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("api: {error}")))
    }

    fn manga_list(series: &[SearchSeriesDto]) -> MangasPage {
        MangasPage {
            mangas: series.iter().map(SearchSeriesDto::to_smanga).collect(),
            has_next_page: series.len() == PAGE_SIZE,
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::CheckBoxPreference {
            key: Some(PREF_SHOW_PREMIUM.to_owned()),
            title: Some("Show premium chapters".to_owned()),
            summary: Some("Include chapters that require coins to read".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.shows_premium()),
            default: false,
        }]
    }

    fn selected(
        changes: &[FilterChange],
        position: i32,
        options: &[(&str, &str)],
    ) -> Option<String> {
        let mut index = 0_usize;
        for change in changes.iter().filter(|change| change.position == position) {
            if let Some(state) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
            {
                index = state;
            }
        }
        options
            .get(index)
            .map(|(_, value)| (*value).to_owned())
            .filter(|value| !value.is_empty())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &url::Url) -> Result<Option<SManga>, SourceError> {
        let base =
            url::Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"series") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1) else {
            return Ok(None);
        };
        let api_url = Self::api_url(
            "series",
            &[
                ("slug", format!("eq.{slug}")),
                ("select", "*,genres(name)".to_owned()),
            ],
        );
        let series: Vec<SeriesInfo> = self.read(&api_url).await?;
        Ok(series.first().map(SeriesInfo::to_smanga))
    }
}

#[async_trait]
impl Source for Webdexscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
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
                name: "Sort By".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
            && let Ok(mut guard) = self.show_premium.lock()
        {
            *guard = show;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * 24;
        let url = Self::api_url(
            "series",
            &[
                ("select", "id,title,slug,cover_url".to_owned()),
                ("order", "view_count.desc".to_owned()),
                ("status", "neq.draft".to_owned()),
                ("offset", offset.to_string()),
                ("limit", "24".to_owned()),
            ],
        );
        let series: Vec<SearchSeriesDto> = self.read(&url).await?;
        Ok(Self::manga_list(&series))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::api_url(
            "series",
            &[
                (
                    "select",
                    "id,title,slug,cover_url,chapters(created_at)".to_owned(),
                ),
                ("chapters.order", "created_at.desc".to_owned()),
                ("chapters.limit", "1".to_owned()),
                ("status", "neq.draft".to_owned()),
            ],
        );
        let series: Vec<SearchSeriesDto> = self.read(&url).await?;
        let mut sorted = series;
        sorted.sort_by_key(|series| std::cmp::Reverse(latest_timestamp(series.chapters.as_ref())));
        let offset = usize::try_from(page - 1).unwrap_or(0) * PAGE_SIZE;
        let total = sorted.len();
        let page_items: Vec<SearchSeriesDto> =
            sorted.into_iter().skip(offset).take(PAGE_SIZE).collect();
        let has_next_page = offset + page_items.len() < total;
        Ok(MangasPage {
            mangas: page_items.iter().map(SearchSeriesDto::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = url::Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let offset = (page - 1) * 24;
        let genre = Self::selected(filters, 0, GENRES);
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(genre) = &genre {
            params.push((
                "select",
                "id,title,slug,cover_url,genres!inner(slug)".to_owned(),
            ));
            params.push(("genres.slug", format!("eq.{genre}")));
        } else {
            params.push(("select", "id,title,slug,cover_url".to_owned()));
        }
        if !query.is_empty() {
            params.push(("title", format!("ilike.%{query}%")));
        }
        if let Some(kind) = Self::selected(filters, 1, TYPES) {
            params.push(("type", format!("eq.{kind}")));
        }
        if let Some(status) = Self::selected(filters, 2, STATUSES) {
            params.push(("status", format!("eq.{status}")));
        }
        params.push(("status", "neq.draft".to_owned()));
        let order = match Self::selected(filters, 3, SORTS).as_deref() {
            Some("popular") => "view_count.desc",
            Some("rating") => "rating.desc",
            Some("a-z") => "title.asc",
            _ => "updated_at.desc",
        };
        params.push(("order", order.to_owned()));
        params.push(("offset", offset.to_string()));
        params.push(("limit", "24".to_owned()));
        let url = Self::api_url("series", &params);
        let series: Vec<SearchSeriesDto> = self.read(&url).await?;
        Ok(Self::manga_list(&series))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = if fetch_details {
            let url = Self::api_url(
                "series",
                &[
                    ("id", format!("eq.{}", manga.url)),
                    ("select", "*,genres(name)".to_owned()),
                ],
            );
            let series: Vec<SeriesInfo> = self.read(&url).await?;
            series.into_iter().next()
        } else {
            None
        };
        let chapter_infos = if fetch_chapters {
            let url = Self::api_url(
                "chapters",
                &[
                    ("series_id", format!("eq.{}", manga.url)),
                    (
                        "select",
                        "id,chapter_number,title,slug,created_at,is_premium,free_at,series(slug)"
                            .to_owned(),
                    ),
                    ("order", "chapter_number.desc".to_owned()),
                ],
            );
            Some(self.read::<Vec<ChapterInfo>>(&url).await?)
        } else {
            None
        };
        let series_slug = series
            .as_ref()
            .map(|series| series.slug.clone())
            .or_else(|| {
                chapter_infos
                    .as_ref()
                    .and_then(|chapters| chapters.first())
                    .and_then(|chapter| chapter.series_slug().map(str::to_owned))
            })
            .or_else(|| {
                manga
                    .memo
                    .get("slug")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .ok_or_else(|| error("Failed to resolve series slug (try refreshing)"))?;
        let mut updated = match &series {
            Some(series) => series.to_smanga(),
            None => manga.clone(),
        };
        if let Some(series) = &series {
            series.update_slug(&mut updated);
        }
        updated.initialized = true;
        let now = (self.now)();
        let updated_chapters = if fetch_chapters {
            chapter_infos.as_ref().map_or(chapters, |infos| {
                let show_premium = self.shows_premium();
                infos
                    .iter()
                    .filter(|chapter| show_premium || !chapter.is_premium(now))
                    .map(|chapter| chapter.to_schapter(&series_slug, chapter.is_premium(now)))
                    .collect::<Vec<_>>()
            })
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(manga) => Some(format!(
                "{BASE_URL}/series/{}",
                memo_text(&manga.memo, "slug")?
            )),
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let series_slug = memo_text(&chapter.memo, "seriesSlug")?;
            let chapter_slug = memo_text(&chapter.memo, "slug")?;
            chapter_urls.push(Some(format!(
                "{BASE_URL}/series/{series_slug}/{chapter_slug}"
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let locked = chapter
            .memo
            .get("isLocked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if locked {
            return Ok(Vec::new());
        }
        let url = Self::api_url(
            "pages",
            &[
                ("chapter_id", format!("eq.{}", chapter.url)),
                ("select", "image_url,page_number".to_owned()),
                ("order", "page_number.asc".to_owned()),
            ],
        );
        let pages: Vec<PageInfo> = self.read(&url).await?;
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(absolute_url(BASE_URL, &page.image_url)),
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
    fn cleans_html_descriptions() {
        assert_eq!(
            clean_description("<p>One</p><p>Two&nbsp;three</p><div>Four</div>"),
            "One\nTwo three\nFour"
        );
        assert_eq!(clean_description("plain"), "plain");
        assert_eq!(
            clean_description("<p>a</p><p></p><p></p><p>b</p>"),
            "a\n\nb"
        );
    }

    #[test]
    fn resolves_absolute_cover_urls() {
        assert_eq!(
            absolute_url(BASE_URL, "/2023/06/cover.webp"),
            "https://webdexscans.com/2023/06/cover.webp"
        );
        assert_eq!(
            absolute_url(BASE_URL, "https://cdn.example/x.webp"),
            "https://cdn.example/x.webp"
        );
    }

    #[test]
    fn parses_instants() {
        assert_eq!(
            parse_instant(Some("2026-12-05T20:32:02.082+00:00")),
            1_796_502_722_082
        );
        assert_eq!(parse_instant(None), 0);
        assert_eq!(parse_instant(Some("nope")), 0);
    }

    #[test]
    fn names_chapters_from_titles_or_numbers() {
        assert_eq!(chapter_name(Some("Prologue"), Some(1.0), false), "Prologue");
        assert_eq!(chapter_name(None, Some(413.0), true), "🔒 Chapter 413");
        assert_eq!(chapter_name(None, None, false), "Chapter");
        assert_eq!(chapter_name(Some("  "), Some(2.0), false), "Chapter 2");
    }

    #[test]
    fn maps_statuses() {
        assert_eq!(status_code(Some("Ongoing")), 1);
        assert_eq!(status_code(Some("completed")), 2);
        assert_eq!(status_code(Some("Hiatus")), 6);
        assert_eq!(status_code(Some("cancelled")), 5);
        assert_eq!(status_code(Some("?")), 0);
    }

    #[test]
    fn builds_api_urls_in_postgrest_order() {
        assert_eq!(
            Webdexscans::api_url(
                "series",
                &[
                    ("select", "id,title,slug,cover_url".to_owned()),
                    ("status", "neq.draft".to_owned()),
                ]
            ),
            "https://apidb.webdexscans.com/rest/v1/series?select=id%2Ctitle%2Cslug%2Ccover_url&status=neq.draft"
        );
    }

    #[test]
    fn keeps_empty_memos_for_unlocked_chapters() {
        let info = ChapterInfo {
            id: "id".to_owned(),
            title: None,
            slug: "chapter-1".to_owned(),
            chapter_number: Some(1.0),
            created_at: None,
            is_premium: false,
            free_at: None,
            series: Some(SeriesSlugDto {
                slug: "series".to_owned(),
            }),
        };
        let chapter = info.to_schapter("series", info.is_premium(0));
        assert_eq!(chapter.name, "Chapter 1");
        assert_eq!(chapter.chapter_number, 1.0);
        assert_eq!(*chapter.memo.get("slug").unwrap(), "chapter-1");
        assert_eq!(*chapter.memo.get("isLocked").unwrap(), false);
    }
}
