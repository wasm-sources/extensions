#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://chikari.moe";
const API_URL: &str = "https://chikari.moe/api";
const SOURCE_ID: i64 = 8_528_134_465_693_373_218;
const NAME: &str = "Chikari";
const PAGE_SIZE: i32 = 36;
const CHAPTERS_PAGE_SIZE: usize = 200;

static TITLE_PREFIX_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:(?:chapter|ch\.?)\s*[0-9.]+\s*[\p{Pd}:.]?\s*|[0-9.]+\s*:\s*)").ok()
});

const SORTS: &[(&str, &str, Option<&str>); 8] = &[
    ("Popularity", "popular", None),
    ("Top Rated", "top_rated", None),
    ("Complete & Bingeable", "bingeable", None),
    ("Hidden Gems", "gems", None),
    ("Trending", "trending-week", Some("week")),
    ("Recently Updated", "updated", None),
    ("Recently Added", "added", None),
    ("Most Bookmarked", "most_bookmarked", Some("week")),
];

const TYPES: &[(&str, &str, bool)] = &[
    ("Manga", "manga", true),
    ("Manhwa", "manhwa", true),
    ("Manhua", "manhua", true),
    ("OEL", "oel", false),
];

const STATUSES: &[(&str, &str)] = &[
    ("Releasing", "releasing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
    ("Upcoming", "upcoming"),
];

const CONTENT_RATINGS: &[(&str, &str)] = &[
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
    ("Pornographic", "pornographic"),
];

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Award Winning", "award_winning"),
    ("Boys Love", "boys_love"),
    ("Comedy", "comedy"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Erotica", "erotica"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender_bender"),
    ("Girls Love", "girls_love"),
    ("Gourmet", "gourmet"),
    ("Harem", "harem"),
    ("Hentai", "hentai"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Josei", "josei"),
    ("Lolicon", "lolicon"),
    ("Mahou Shoujo", "mahou_shoujo"),
    ("Martial Arts", "martial_arts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "school_life"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shotacon", "shotacon"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo_ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen_ai"),
    ("Slice of Life", "slice_of_life"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Suspense", "suspense"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

#[derive(Deserialize)]
struct SeriesListDto {
    items: Vec<SeriesDto>,
    total: i32,
}

#[derive(Deserialize)]
struct SeriesDto {
    slug: String,
    title: String,
    cover_url: Option<String>,
}

impl SeriesDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/series/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct AuthorDto {
    name: String,
    role: String,
}

#[derive(Deserialize)]
struct SeriesDetailsDto {
    slug: String,
    title: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    description: Option<String>,
    year: Option<i32>,
    cover_url: Option<String>,
    rating: Option<f64>,
    rating_count: Option<i32>,
    genres: Vec<GenreDto>,
    authors: Vec<AuthorDto>,
    alt_titles: Vec<String>,
    anilist_id: Option<i64>,
    mal_id: Option<i64>,
    mangaupdates_id: Option<String>,
}

#[derive(Deserialize)]
struct ChapterListDto {
    items: Vec<ChapterDto>,
    total: usize,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: Option<f64>,
    title: Option<String>,
    created_at: Option<String>,
    scans: Vec<ScanDto>,
}

#[derive(Deserialize)]
struct ScanDto {
    slug: String,
    name: String,
}

#[derive(Deserialize)]
struct PagesDto {
    pages: Vec<String>,
}

impl SeriesDetailsDto {
    fn to_smanga(&self) -> SManga {
        let author = self
            .authors
            .iter()
            .filter(|author| author.role != "artist")
            .map(|author| author.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let artist = self
            .authors
            .iter()
            .filter(|author| author.role == "artist")
            .map(|author| author.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let genres = self
            .kind
            .iter()
            .map(|kind| capitalize(kind))
            .chain(self.genres.iter().map(|genre| genre.name.clone()))
            .collect::<Vec<_>>();
        let genre = genres.join(", ");
        let mut manga = SManga {
            url: format!("/series/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            author: Some(author).filter(|value| !value.is_empty()),
            artist: Some(artist).filter(|value| !value.is_empty()),
            genres,
            alt_titles: self.alt_titles.clone(),
            rating: self.rating.and_then(|score| {
                ext_common::metadata::rating_from_scale(score, 10.0, self.rating_count)
            }),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            extra_info: [("Year", self.year.map(|v| v.to_string()))]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.to_owned(),
                            value,
                        })
                })
                .collect(),
            external_links: series_links(self)
                .into_iter()
                .filter_map(|(label, url)| {
                    url.map(|url| ext_common::api::ExternalLink {
                        label: label.to_owned(),
                        url,
                        language: None,
                    })
                })
                .collect(),
            trackers: [
                (ext_common::api::MangaTracker::AniList, self.anilist_id),
                (ext_common::api::MangaTracker::MyAnimeList, self.mal_id),
                (
                    ext_common::api::MangaTracker::MangaUpdates,
                    self.mangaupdates_id
                        .as_deref()
                        .and_then(|s| i64::from_str_radix(s, 36).ok()),
                ),
            ]
            .into_iter()
            .filter_map(|(key, id)| id.map(|id| (key, id.to_string())))
            .collect(),
            genre: Some(genre).filter(|value| !value.is_empty()),
            status: match self.status.as_deref() {
                Some("releasing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                Some("cancelled") => 5,
                _ => 0,
            },
            ..SManga::default()
        };
        manga.description = description(self);
        manga
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn markdown_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the star count is clamped to 0..=10"
    )]
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as i32;
    format!(
        "{}{}{}",
        "★".repeat(usize::try_from(halves / 2).unwrap_or_default()),
        "✬".repeat(usize::try_from(halves % 2).unwrap_or_default()),
        "☆".repeat(usize::try_from(5 - (halves + 1) / 2).unwrap_or_default())
    )
}

fn markdown_number(rating: f64) -> String {
    let mut text = format!("{rating:.2}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

fn escape_inline(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn escape_line_start(line: &str) -> String {
    let escaped = escape_inline(line);
    let Some(first) = escaped.chars().next() else {
        return escaped;
    };
    let after_first = escaped.chars().nth(1);
    let starts_list_item =
        (first == '-' || first == '+') && after_first.is_none_or(char::is_whitespace);
    let hashes = escaped
        .chars()
        .take_while(|character| *character == '#')
        .count();
    let starts_heading =
        (1..=6).contains(&hashes) && escaped.chars().nth(hashes).is_none_or(char::is_whitespace);
    let only_delimiters = escaped
        .chars()
        .all(|character| "-=:|~ \t".contains(character));
    if first == '>'
        || starts_list_item
        || starts_heading
        || escaped.starts_with("~~~")
        || only_delimiters
    {
        return format!("\\{escaped}");
    }
    let digits = escaped.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && matches!(escaped.chars().nth(digits), Some('.' | ')'))
        && escaped
            .chars()
            .nth(digits + 1)
            .is_none_or(char::is_whitespace)
    {
        return format!("{}\\{}", &escaped[..digits], &escaped[digits..]);
    }
    escaped
}

fn escape_markdown(text: &str) -> String {
    text.lines()
        .map(|line| escape_line_start(line.trim_start_matches([' ', '\t'])))
        .collect::<Vec<_>>()
        .join("\n")
}

fn markdown_list(label: &str, items: Vec<String>) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    Some(format!(
        "**{}:**\n{}",
        escape_markdown(label),
        items
            .into_iter()
            .map(|item| format!("- {item}"))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

#[derive(Default)]
struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownBuilder {
    fn add(&mut self, section: Option<String>) {
        if section
            .as_deref()
            .is_none_or(|section| section.trim().is_empty())
        {
            return;
        }
        if let Some(section) = section {
            self.sections.push(section);
        }
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if self.last_is_rating {
            if let Some(last) = self.sections.last_mut() {
                last.push('\n');
                last.push_str(&text);
            }
        } else if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" \u{b7} ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    fn build(self) -> Option<String> {
        let kept = self
            .sections
            .into_iter()
            .filter(|section| !section.trim().is_empty())
            .collect::<Vec<_>>();
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

fn series_links(details: &SeriesDetailsDto) -> [(&'static str, Option<String>); 3] {
    [
        (
            "AniList",
            details
                .anilist_id
                .map(|id| format!("https://anilist.co/manga/{id}")),
        ),
        (
            "MyAnimeList",
            details
                .mal_id
                .map(|id| format!("https://myanimelist.net/manga/{id}")),
        ),
        (
            "MangaUpdates",
            details
                .mangaupdates_id
                .as_ref()
                .map(|id| format!("https://www.mangaupdates.com/series/{id}")),
        ),
    ]
}
fn description(details: &SeriesDetailsDto) -> Option<String> {
    let mut builder = MarkdownBuilder::default();
    let rating = details
        .rating
        .filter(|rating| rating.is_finite())
        .map(|rating| {
            let votes = details
                .rating_count
                .map_or_else(String::new, |count| format!(" ({count})"));
            format!(
                "{} {}{votes}",
                markdown_stars(rating, 10.0),
                markdown_number(rating)
            )
        });
    builder.add(rating);
    builder.last_is_rating = details.rating.is_some_and(f64::is_finite);
    builder.add_inline(details.year.map(|year| escape_markdown(&year.to_string())));
    builder.add(
        details
            .description
            .as_ref()
            .map(|text| text.trim().to_owned()),
    );
    let mut titles: Vec<String> = details
        .alt_titles
        .iter()
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty())
        .collect();
    let mut unique: Vec<String> = Vec::new();
    for title in titles.drain(..) {
        if !unique.contains(&title) {
            unique.push(title);
        }
    }
    builder.add(markdown_list(
        "Alternative Names",
        unique
            .into_iter()
            .map(|title| escape_markdown(&title))
            .collect(),
    ));
    let links = series_links(details);
    builder.add(markdown_list(
        "Links",
        links
            .into_iter()
            .filter_map(|(text, url)| url.map(|url| format!("[{}]({url})", escape_markdown(text))))
            .collect(),
    ));
    builder.build()
}

fn chapter_number(value: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = value as f32;
    number
}

fn chapter_token(number: f64) -> String {
    let raw = format!("{number}");
    raw.strip_suffix(".0")
        .map_or_else(|| raw.clone(), str::to_owned)
}

fn parse_instant(value: Option<&str>) -> i64 {
    value
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

impl ChapterDto {
    fn to_schapters(&self, series_url: &str) -> Vec<SChapter> {
        let token = self
            .number
            .map_or_else(|| "oneshot".to_owned(), chapter_token);
        let mut name = if self.number.is_none() {
            "Oneshot".to_owned()
        } else {
            format!("Chapter {token}")
        };
        let title = self
            .title
            .as_ref()
            .map(|title| {
                TITLE_PREFIX_RE.as_ref().map_or_else(
                    || title.clone(),
                    |regex| regex.replace_all(title, "").into_owned(),
                )
            })
            .filter(|title| !title.trim().is_empty());
        if let Some(title) = title {
            name.push_str(": ");
            name.push_str(title.trim());
        }
        let chapter = SChapter {
            url: format!("{series_url}/{token}"),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.number.unwrap_or(f64::NAN),
            )),
            chapter_number: self.number.map_or(-1.0, chapter_number),
            date_upload: parse_instant(self.created_at.as_deref()),
            ..SChapter::default()
        };
        if self.scans.is_empty() {
            return vec![chapter];
        }
        self.scans
            .iter()
            .map(|scan| SChapter {
                url: format!("{}?scan={}", chapter.url, scan.slug),
                name: chapter.name.clone(),
                number: chapter.number.clone(),
                scanlators: vec![scan.name.clone()],
                chapter_number: chapter.chapter_number,
                date_upload: chapter.date_upload,
                scanlator: Some(scan.name.clone()),
                ..SChapter::default()
            })
            .collect()
    }
}

fn checked_states(changes: &[FilterChange], position: i32, defaults: &[bool]) -> Vec<bool> {
    let mut states = defaults.to_vec();
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = value;
        }
    }
    states
}

fn tri_states(changes: &[FilterChange], options: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for change in changes.iter().filter(|change| change.position == 4) {
        if let Some(inner) = change.group_change.as_deref()
            && let Ok(index) = usize::try_from(inner.position)
            && let Some((_, slug)) = options.get(index)
        {
            match inner.tri_state {
                Some(TriState::Include) => included.push((*slug).to_owned()),
                Some(TriState::Exclude) => excluded.push((*slug).to_owned()),
                _ => {}
            }
        }
    }
    (included, excluded)
}

fn api_url() -> Result<Url, SourceError> {
    Url::parse(API_URL).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
}

fn push_segments(url: &mut Url, path: &str) -> Result<(), SourceError> {
    let mut segments = url
        .path_segments_mut()
        .map_err(|()| SourceError::Other("cannot append path segments".to_owned()))?;
    for segment in path.trim_start_matches('/').split('/') {
        segments.push(segment);
    }
    Ok(())
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
    let sort_index = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    let (_, sort, period) = SORTS.get(sort_index).copied().unwrap_or(SORTS[0]);
    let types = checked_states(changes, 1, &[true, true, true, false]);
    let types = TYPES
        .iter()
        .zip(types)
        .filter(|(_, checked)| *checked)
        .map(|((_, id, _), _)| *id)
        .collect::<Vec<_>>();
    let types = if types.is_empty() {
        TYPES
            .iter()
            .filter(|(_, _, default)| *default)
            .map(|(_, id, _)| *id)
            .collect()
    } else {
        types
    };
    let statuses = checked_states(changes, 2, &[false; STATUSES.len()]);
    let statuses = STATUSES
        .iter()
        .zip(statuses)
        .filter(|(_, checked)| *checked)
        .map(|((_, id), _)| *id)
        .collect::<Vec<_>>();
    let ratings = checked_states(changes, 3, &[true; CONTENT_RATINGS.len()]);
    let ratings = CONTENT_RATINGS
        .iter()
        .zip(ratings)
        .filter(|(_, checked)| *checked)
        .map(|((_, id), _)| *id)
        .collect::<Vec<_>>();
    let (included, excluded) = tri_states(changes, GENRES);

    let mut url = api_url()?;
    push_segments(&mut url, "series")?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("sort", sort);
        if let Some(period) = period {
            pairs.append_pair("period", period);
        }
        if !query.trim().is_empty() {
            pairs.append_pair("q", query.trim());
        }
        for kind in &types {
            pairs.append_pair("type", kind);
        }
        for status in &statuses {
            pairs.append_pair("status", status);
        }
        for genre in &included {
            pairs.append_pair("genre", genre);
        }
        for genre in &excluded {
            pairs.append_pair("genre_exclude", genre);
        }
        if !ratings.is_empty() {
            pairs.append_pair("content_rating", &ratings.join(","));
        }
        pairs.append_pair("limit", &PAGE_SIZE.to_string());
        pairs.append_pair("offset", &((page - 1) * PAGE_SIZE).to_string());
    }
    Ok(url.to_string())
}

pub struct Chikari {
    info: SourceInfo,
    net: Net,
}

impl Chikari {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn series_list(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(page, query, changes)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let dto: SeriesListDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: dto.items.iter().map(SeriesDto::to_smanga).collect(),
            has_next_page: page * PAGE_SIZE < dto.total,
        })
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let mut url = api_url()?;
        push_segments(&mut url, &manga.url)?;
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let dto: SeriesDetailsDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.to_smanga())
    }

    fn chapter_page_url(manga: &SManga, offset: usize) -> Result<String, SourceError> {
        let mut url = api_url()?;
        push_segments(&mut url, &manga.url)?;
        push_segments(&mut url, "chapters")?;
        url.query_pairs_mut()
            .append_pair("order", "desc")
            .append_pair("limit", &CHAPTERS_PAGE_SIZE.to_string())
            .append_pair("offset", &offset.to_string());
        Ok(url.to_string())
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let mut items: Vec<ChapterDto> = Vec::new();
        loop {
            let url = Self::chapter_page_url(manga, items.len())?;
            let response = self.net.send(Request::get(url)).await?.success()?;
            let dto: ChapterListDto = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let page_len = dto.items.len();
            let total = dto.total;
            items.extend(dto.items);
            if page_len == 0 || items.len() >= total {
                break;
            }
        }
        Ok(items
            .iter()
            .flat_map(|chapter| chapter.to_schapters(&manga.url))
            .collect())
    }

    fn build_filters() -> Vec<Filter> {
        let group = |name: &str, options: &[(&str, &str, bool)]| Filter::Group {
            name: name.to_owned(),
            filters: options
                .iter()
                .map(|(label, _, default)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: *default,
                })
                .collect(),
        };
        let checkbox_group = |name: &str, options: &[(&str, &str)], default: bool| Filter::Group {
            name: name.to_owned(),
            filters: options
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default,
                })
                .collect(),
        };
        vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS
                    .iter()
                    .map(|(name, _, _)| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            group("Type", TYPES),
            checkbox_group("Status", STATUSES, false),
            checkbox_group("Content rating", CONTENT_RATINGS, true),
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(label, _)| Filter::TriState {
                        name: (*label).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
        ]
    }
}

#[async_trait]
impl Source for Chikari {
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
        self.series_list(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let index = i32::try_from(
            SORTS
                .iter()
                .position(|(_, value, _)| *value == "updated")
                .unwrap_or_default(),
        )
        .unwrap_or_default();
        let change = FilterChange {
            position: 0,
            select_state: Some(index),
            ..FilterChange::default()
        };
        self.series_list(page, "", &[change]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.series_list(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let mut details = self.details(&manga).await?;
            details.initialized = true;
            Some(details)
        } else {
            None
        };
        let chapters = if fetch_chapters {
            self.chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details.unwrap_or(manga),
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let parsed = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
        let slug = segments.get(1).copied().unwrap_or_default();
        let number = segments.get(2).copied().unwrap_or_default();
        let scan = parsed
            .query_pairs()
            .find(|(key, _)| key == "scan")
            .map(|(_, value)| value.into_owned());
        let mut url = api_url()?;
        push_segments(&mut url, "series")?;
        push_segments(&mut url, slug)?;
        push_segments(&mut url, "chapters")?;
        push_segments(&mut url, number)?;
        if let Some(scan) = scan {
            url.query_pairs_mut().append_pair("scan", &scan);
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let dto: PagesDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto
            .pages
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_put_the_defaults_in_order() {
        let url = search_url(1, "", &[]).expect("valid url");
        assert_eq!(
            url,
            "https://chikari.moe/api/series?sort=popular&type=manga&type=manhwa&type=manhua&content_rating=safe%2Csuggestive%2Cerotica%2Cpornographic&limit=36&offset=0"
        );
        let change = FilterChange {
            position: 0,
            select_state: Some(7),
            ..FilterChange::default()
        };
        let url = search_url(2, " love ", &[change]).expect("valid url");
        assert_eq!(
            url,
            "https://chikari.moe/api/series?sort=most_bookmarked&period=week&q=love&type=manga&type=manhwa&type=manhua&content_rating=safe%2Csuggestive%2Cerotica%2Cpornographic&limit=36&offset=36"
        );
    }

    #[test]
    fn unchecked_types_fall_back_to_the_defaults() {
        let changes = TYPES
            .iter()
            .enumerate()
            .map(|(index, _)| FilterChange {
                position: 1,
                group_change: Some(Box::new(FilterChange {
                    position: i32::try_from(index).unwrap_or_default(),
                    check_box_state: Some(false),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            })
            .collect::<Vec<_>>();
        let url = search_url(1, "", &changes).expect("valid url");
        assert!(url.contains("type=manga&type=manhwa&type=manhua"));
    }

    #[test]
    fn chapter_tokens_drop_the_trailing_zero() {
        assert_eq!(chapter_token(351.0), "351");
        assert_eq!(chapter_token(8.5), "8.5");
    }

    #[test]
    fn chapter_titles_lose_the_repeated_number() {
        let regex = TITLE_PREFIX_RE.as_ref().expect("regex");
        assert_eq!(regex.replace_all("Chapter 1 Prologue", ""), "Prologue");
        assert_eq!(regex.replace_all("1: Prologue", ""), "Prologue");
        assert_eq!(regex.replace_all("Prologue", ""), "Prologue");
    }

    #[test]
    fn ratings_render_stars_and_trimmed_numbers() {
        assert_eq!(markdown_stars(8.1, 10.0), "★★★★☆");
        assert_eq!(markdown_stars(10.0, 10.0), "★★★★★");
        assert_eq!(markdown_stars(0.0, 10.0), "☆☆☆☆☆");
        assert_eq!(markdown_number(8.1), "8.1");
        assert_eq!(markdown_number(8.0), "8");
        assert_eq!(markdown_number(8.55), "8.55");
    }
}
