#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::{Sections, escape_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://inkora.spacely.tech";
const API_URL: &str = "https://api.spacely.tech/manhwa/index";
const SOURCE_ID: i64 = 3_924_688_286_823_005_722;
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORT_FILTER_POSITION: i32 = 0;
const TYPE_FILTER_POSITION: i32 = 1;
const STATUS_FILTER_POSITION: i32 = 2;
const DEMOGRAPHIC_FILTER_POSITION: i32 = 3;
const GENRE_FILTER_POSITION: i32 = 4;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const CANCELLED_STATUS: i32 = 5;
const ON_HIATUS_STATUS: i32 = 6;
const DEFAULT_SORT: usize = 2;

const SORTS: &[(&str, &str)] = &[
    ("Most relevant", "relevance"),
    ("Latest update", "updated"),
    ("Most popular", "follows"),
    ("Highest rated", "rating"),
    ("Newest added", "created"),
    ("Release year", "year"),
    ("Trending 7d", "views_7d"),
    ("Trending 1mo", "views_1mo"),
];
const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
    ("Other", "other"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Releasing", "releasing"),
    ("Completed", "finished"),
    ("Hiatus", "on_hiatus"),
    ("Dropped", "discontinued"),
];
const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Josei", "josei"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
];

#[derive(Deserialize)]
struct MangaListDto {
    results: Vec<MangaDto>,
    #[serde(rename = "hasNextPage")]
    has_next_page: bool,
}

#[derive(Deserialize)]
struct MangaDto {
    id: String,
    title: String,
    image: Option<String>,
}

#[derive(Deserialize)]
struct GenreListDto {
    genres: Vec<GenreDto>,
}

#[derive(Clone, Deserialize)]
struct GenreDto {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
struct InfoDto {
    id: String,
    title: String,
    #[serde(rename = "altTitles", default)]
    alt_titles: Vec<String>,
    image: Option<String>,
    description: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    rating: Option<f64>,
    #[serde(rename = "ratingCount")]
    rating_count: Option<i64>,
    year: Option<i32>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Clone, Deserialize)]
struct ChapterDto {
    id: String,
    title: Option<String>,
    #[serde(rename = "chapterNumber")]
    chapter_number: Option<f64>,
    #[serde(rename = "releaseDate")]
    release_date: Option<String>,
    #[serde(rename = "scanGroup")]
    scan_group: Option<ScanGroupDto>,
    #[serde(default)]
    versions: Vec<Self>,
}

#[derive(Clone, Deserialize)]
struct ScanGroupDto {
    name: String,
}

#[derive(Deserialize)]
struct PageListDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    page: i32,
    img: String,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.image.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl InfoDto {
    fn to_smanga(&self) -> SManga {
        let genres = self.build_genres();
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.image.clone(),
            artist: Some(self.artists.join(", ")).filter(|value| !value.is_empty()),
            author: Some(self.authors.join(", ")).filter(|value| !value.is_empty()),
            description: self.build_description(),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: self.rating.and_then(|score| {
                ext_common::metadata::rating_from_scale(
                    score,
                    10.0,
                    self.rating_count.and_then(|v| i32::try_from(v).ok()),
                )
            }),
            alt_titles: self
                .alt_titles
                .iter()
                .filter(|s| **s != self.title)
                .cloned()
                .collect(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            genres,
            status: match self.status.as_deref() {
                Some("releasing" | "ongoing") => ONGOING_STATUS,
                Some("finished" | "completed") => COMPLETED_STATUS,
                Some("on_hiatus" | "hiatus") => ON_HIATUS_STATUS,
                Some("discontinued" | "cancelled") => CANCELLED_STATUS,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn build_genres(&self) -> Vec<String> {
        let mut genres: Vec<String> = Vec::new();
        if let Some(kind) = &self.kind {
            genres.push(kind.clone());
        }
        for genre in &self.genres {
            let formatted = uppercase_first(&genre.replace('_', " "));
            if !genres.contains(&formatted) {
                genres.push(formatted);
            }
        }
        genres
    }

    fn build_description(&self) -> Option<String> {
        let mut sections = Sections::new();
        if let Some(rating) = self.rating.filter(|rating| rating.is_finite()) {
            let votes = self
                .rating_count
                .map_or_else(String::new, |count| format!(" ({count})"));
            sections.rating(&format!(
                "{} {}{votes}",
                rating_stars(rating),
                decimal(rating)
            ));
        }
        sections.info(&[self.year.map(|year| year.to_string())]);
        sections.add(
            self.description
                .as_deref()
                .map(|text| escape_markdown(text.trim()))
                .as_deref(),
        );
        let alternatives: Vec<String> = self
            .alt_titles
            .iter()
            .filter(|title| **title != self.title)
            .cloned()
            .collect();
        sections.alt_titles(&alternatives);
        sections.build()
    }

    fn to_schapters(&self) -> Vec<SChapter> {
        let mut seen = Vec::new();
        let mut chapters = Vec::new();
        for chapter in &self.chapters {
            for entry in std::iter::once(chapter).chain(chapter.versions.iter()) {
                if seen.contains(&entry.id) {
                    continue;
                }
                seen.push(entry.id.clone());
                chapters.push(entry.to_schapter(&self.id));
            }
        }
        chapters
    }
}

impl ChapterDto {
    fn to_schapter(&self, manga_id: &str) -> SChapter {
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || format!("Chapter {}", kotlin_float(self.chapter_number)),
                str::to_owned,
            );
        SChapter {
            url: format!("{manga_id}/{}", self.id),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number.unwrap_or(f64::NAN),
            )),
            scanlators: self.scan_group.iter().map(|g| g.name.clone()).collect(),
            chapter_number: self
                .chapter_number
                .and_then(|n| n.to_string().parse().ok())
                .unwrap_or(-1.0),
            scanlator: self.scan_group.as_ref().map(|group| group.name.clone()),
            date_upload: self.release_date.as_deref().map_or(0, parse_instant),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn kotlin_float(number: Option<f64>) -> String {
    match number {
        Some(value) if value.fract() == 0.0 => {
            format!("{value:.1}").trim_end_matches(".0").to_owned()
        }
        Some(value) => value.to_string(),
        None => "null".to_owned(),
    }
}

fn uppercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn rating_stars(rating: f64) -> String {
    let halves = (rating - 0.5_f64).ceil().clamp(0.0, 10.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to 0..=10 before the cast"
    )]
    let halves = halves as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn decimal(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded}")
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

pub struct Inkora {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

impl Inkora {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Inkora".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Inkora ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/title/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let manga_id = chapter
            .url
            .split_once('/')
            .map_or(chapter.url.as_str(), |(id, _)| id);
        let file = chapter
            .url
            .split_once('/')
            .map_or(chapter.url.as_str(), |(_, file)| file);
        segment_url(BASE_URL, &["manhwa", manga_id, "read", file])
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(cached) = self.cached_genres() {
            return Ok(cached);
        }
        let dto: GenreListDto = self.get_json(&format!("{API_URL}/genres")).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(dto.genres.clone());
        }
        Ok(dto.genres)
    }

    fn genre_options(&self) -> Vec<(String, String)> {
        self.cached_genres()
            .unwrap_or_default()
            .into_iter()
            .map(|genre| (genre.name, genre.slug))
            .collect()
    }

    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let dto: MangaListDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: dto.results.iter().map(MangaDto::to_smanga).collect(),
            has_next_page: dto.has_next_page,
        })
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/advanced-search"))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        let sort_state = select_state(filters, SORT_FILTER_POSITION);
        let sort = SORTS.get(sort_state).map_or("follows", |(_, value)| *value);
        let genre_options = self.genre_options();
        let mut pairs: Vec<(&str, String)> = vec![
            ("page", page.to_string()),
            ("per_page", PAGE_SIZE.to_string()),
        ];
        if !query.trim().is_empty() {
            pairs.push(("q", query.trim().to_owned()));
        }
        let groups = [
            ("types", boxed(TYPES), TYPE_FILTER_POSITION),
            ("status", boxed(STATUSES), STATUS_FILTER_POSITION),
            (
                "demographics",
                boxed(DEMOGRAPHICS),
                DEMOGRAPHIC_FILTER_POSITION,
            ),
        ];
        for (param, options, position) in groups {
            if let Some(value) = checked_values(filters, position, &options) {
                pairs.push((param, value));
            }
        }
        if let Some(value) = checked_values(filters, GENRE_FILTER_POSITION, &genre_options) {
            pairs.push(("genres", value));
            pairs.push(("genres_mode", "and".to_owned()));
        }
        pairs.push(("sort", sort.to_owned()));
        pairs.push(("order", "desc".to_owned()));
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in &pairs {
                query.append_pair(key, value);
            }
        }
        if let Some(query) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&query));
        }
        Ok(url.into())
    }

    async fn info(&self, manga_id: &str) -> Result<InfoDto, SourceError> {
        self.get_json(&segment_url(API_URL, &["info", manga_id]))
            .await
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if url.host_str().map(str::to_owned) != base_host {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(path) = segments.first().copied() else {
            return Ok(None);
        };
        if path != "title" && path != "manhwa" {
            return Ok(None);
        }
        let Some(manga_id) = segments.get(1).copied().filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        Ok(Some(self.info(manga_id).await?.to_smanga()))
    }
}

fn segment_url(base: &str, segments: &[&str]) -> String {
    let Ok(mut url) = Url::parse(base) else {
        return format!("{base}/{}", segments.join("/"));
    };
    {
        let Ok(mut path) = url.path_segments_mut() else {
            return format!("{base}/{}", segments.join("/"));
        };
        for segment in segments {
            path.push(segment);
        }
    }
    url.into()
}

fn boxed(options: &[(&str, &str)]) -> Vec<(String, String)> {
    options
        .iter()
        .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
        .collect()
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(DEFAULT_SORT)
}

fn checked_values(
    filters: &[FilterChange],
    position: i32,
    options: &[(String, String)],
) -> Option<String> {
    let mut values = Vec::new();
    for change in filters.iter().filter(|change| change.position == position) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(index) = usize::try_from(inner.position)
            && let Some((_, value)) = options.get(index)
        {
            values.push(value.clone());
        }
    }
    (!values.is_empty()).then(|| values.join(","))
}

#[async_trait]
impl Source for Inkora {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: i32::try_from(DEFAULT_SORT).unwrap_or(0),
            },
            checkbox_group("Type", TYPES),
            checkbox_group("Status", STATUSES),
            checkbox_group("Demographic", DEMOGRAPHICS),
        ];
        if let Some(genres) = self.cached_genres() {
            filters.push(Filter::Group {
                name: "Genres (all must match)".to_owned(),
                filters: genres
                    .into_iter()
                    .map(|genre| Filter::CheckBox {
                        name: genre.name,
                        default: false,
                    })
                    .collect(),
            });
            return Ok(filters);
        }
        let _preload = self.load_genres().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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
        let url = self.search_url(page, "", &[])?;
        self.list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("{API_URL}/latest?page={page}")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let url = self.search_url(page, query, filters)?;
        self.list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let info = self.info(&manga.url).await?;
        Ok(MangaUpdate {
            manga: info.to_smanga(),
            chapters: info.to_schapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let file = chapter
            .url
            .split_once('/')
            .map_or(chapter.url.as_str(), |(_, file)| file);
        let dto: PageListDto = self
            .get_json(&segment_url(API_URL, &["read", file]))
            .await?;
        let mut pages = dto.pages;
        pages.sort_by_key(|page| page.page);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.img),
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn http_url(query: &str) -> Option<Url> {
    let trimmed = query.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return None;
    }
    Url::parse(trimmed).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_ratings_like_the_original() {
        assert_eq!(decimal(8.446_055_714_285_71), "8.45");
        assert_eq!(decimal(8.0), "8");
        assert_eq!(decimal(7.25), "7.25");
        assert_eq!(rating_stars(8.446_055_714_285_71), "★★★★☆");
        assert_eq!(rating_stars(10.0), "★★★★★");
        assert_eq!(rating_stars(0.0), "☆☆☆☆☆");
    }

    #[test]
    fn builds_chapter_names_and_urls() {
        let chapter = ChapterDto {
            id: "mkt-chainsaw-man.21890~c232".to_owned(),
            title: None,
            chapter_number: Some(232.0),
            release_date: Some("2026-03-25T00:00:00Z".to_owned()),
            scan_group: Some(ScanGroupDto {
                name: "MangaKatana".to_owned(),
            }),
            versions: Vec::new(),
        };
        let chapter = chapter.to_schapter("al-105778");
        assert_eq!(chapter.name, "Chapter 232");
        assert_eq!(chapter.url, "al-105778/mkt-chainsaw-man.21890~c232");
        assert_eq!(chapter.number.as_deref(), Some("232"));
        assert_eq!(chapter.scanlators, ["MangaKatana"]);
        assert_eq!(chapter.chapter_number, 232.0);
        assert_eq!(chapter.scanlator.as_deref(), Some("MangaKatana"));
        assert_eq!(
            Inkora::chapter_url(&chapter),
            "https://inkora.spacely.tech/manhwa/al-105778/read/mkt-chainsaw-man.21890~c232"
        );
    }

    #[test]
    fn merges_chapter_versions_by_id() {
        let info = InfoDto {
            id: "al-105778".to_owned(),
            title: "Chainsaw Man".to_owned(),
            alt_titles: Vec::new(),
            image: None,
            description: None,
            genres: Vec::new(),
            status: Some("completed".to_owned()),
            kind: Some("Manga".to_owned()),
            rating: None,
            rating_count: None,
            year: None,
            authors: Vec::new(),
            artists: Vec::new(),
            chapters: vec![
                ChapterDto {
                    id: "a".to_owned(),
                    title: None,
                    chapter_number: Some(1.0),
                    release_date: None,
                    scan_group: None,
                    versions: vec![ChapterDto {
                        id: "b".to_owned(),
                        title: None,
                        chapter_number: Some(1.0),
                        release_date: None,
                        scan_group: None,
                        versions: Vec::new(),
                    }],
                },
                ChapterDto {
                    id: "b".to_owned(),
                    title: None,
                    chapter_number: Some(1.0),
                    release_date: None,
                    scan_group: None,
                    versions: Vec::new(),
                },
            ],
        };
        let chapters = info.to_schapters();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "al-105778/a");
        assert_eq!(chapters.get(1).unwrap().url, "al-105778/b");
    }

    #[test]
    fn builds_descriptions_and_genres() {
        let info = InfoDto {
            id: "al-105778".to_owned(),
            title: "Chainsaw Man".to_owned(),
            alt_titles: vec!["CSM".to_owned(), "Chainsaw Man".to_owned()],
            image: Some("cover.png".to_owned()),
            description: Some("*Source: VIZ Media*".to_owned()),
            genres: vec!["action".to_owned(), "award_winning".to_owned()],
            status: Some("completed".to_owned()),
            kind: Some("Manga".to_owned()),
            rating: Some(8.446_055_714_285_71),
            rating_count: Some(48_540),
            year: Some(2018),
            authors: vec!["Tatsuki Fujimoto".to_owned()],
            artists: Vec::new(),
            chapters: Vec::new(),
        };
        assert_eq!(
            info.build_description().as_deref(),
            Some(
                "★★★★☆ 8.45 (48540)\n2018\n\n\\*Source: VIZ Media\\*\n\n**Alternative Names:**\n- CSM"
            )
        );
        let manga = info.to_smanga();
        assert_eq!(manga.original_language.as_deref(), Some("ja"));
        assert_eq!(manga.alt_titles, ["CSM"]);
        assert_eq!(manga.genres, ["Manga", "Action", "Award winning"]);
        assert_eq!(
            manga.rating.map(|r| (r.score, r.votes)),
            Some((84, Some(48_540)))
        );
        assert_eq!(manga.genre.as_deref(), Some("Manga, Action, Award winning"));
        assert_eq!(manga.author.as_deref(), Some("Tatsuki Fujimoto"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.status, COMPLETED_STATUS);
    }

    #[test]
    fn reads_checked_filter_groups() {
        let options = boxed(TYPES);
        let change = |position: i32, checked: bool| FilterChange {
            position: TYPE_FILTER_POSITION,
            group_change: Some(Box::new(FilterChange {
                position,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            checked_values(
                &[change(0, true), change(2, true)],
                TYPE_FILTER_POSITION,
                &options
            )
            .as_deref(),
            Some("manhwa,manga")
        );
        assert_eq!(
            checked_values(&[change(1, false)], TYPE_FILTER_POSITION, &options),
            None
        );
        assert_eq!(select_state(&[], SORT_FILTER_POSITION), DEFAULT_SORT);
    }
}
