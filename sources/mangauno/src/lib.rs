#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga.uno";
const API_URL: &str = "https://manga.uno/api";
const IMG_API_URL: &str = "https://xz7.fstr-cdn.com";
const SOURCE_ID: i64 = 4_237_239_660_432_093_896;
const TITLE_PREF: &str = "PREF_TITLE_LANG";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PAGE_SIZE: i32 = 24;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 3;
const STATUS_CANCELLED: i32 = 4;
const STATUS_UNKNOWN: i32 = 0;

const TYPE_VALUES: &[&str] = &["", "manga", "manhwa", "manhua", "webtoon"];
const STATUS_VALUES: &[&str] = &["", "ongoing", "completed", "hiatus", "cancelled"];
const SORT_VALUES: &[&str] = &["popularity", "score", "latest", "az", "newest", "oldest"];

#[derive(Deserialize)]
struct ListResponse {
    data: Vec<MangaDto>,
}

#[derive(Deserialize)]
struct MangaDto {
    slug: String,
    english_title: Option<String>,
    japanese_title: Option<String>,
    title: String,
    cover: Option<String>,
}

#[derive(Deserialize)]
struct DetailsResponse {
    manga: MangaDetailsDto,
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct MangaDetailsDto {
    slug: String,
    english_title: Option<String>,
    japanese_title: Option<String>,
    title: String,
    cover: Option<String>,
    synopsis: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    genres: Option<String>,
    tags: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    anilist_id: Option<i64>,
    mal_id: Option<i64>,
    mangadex_id: Option<String>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    chapter_number: Option<String>,
    volume: Option<i32>,
    title: Option<String>,
    source: Option<String>,
    source_group_name: Option<String>,
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct PageListResponse {
    chapter: PageListChapterDto,
}

#[derive(Deserialize)]
struct PageListChapterDto {
    page_count: i32,
}

pub struct Mangauno {
    info: SourceInfo,
    net: Net,
    title_language: Mutex<String>,
    now: Clock,
}

impl Mangauno {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga.uno".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Manga.uno ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            title_language: Mutex::new("english".to_owned()),
            now,
        }
    }

    fn year(&self) -> i32 {
        year_of((self.now)())
    }

    fn use_english_title(&self) -> bool {
        self.title_language
            .lock()
            .is_ok_and(|guard| guard.as_str() == "english")
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self
            .title_language
            .lock()
            .map_or_else(|_| "english".to_owned(), |guard| guard.clone());
        vec![Preference::ListPreference {
            key: Some(TITLE_PREF.to_owned()),
            title: Some("Title Language".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some("english".to_owned()),
            entries: vec!["English Title".to_owned(), "Japanese Title".to_owned()],
            entry_values: vec!["english".to_owned(), "japanese".to_owned()],
        }]
    }

    async fn list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/{path}?page={page}&limit={PAGE_SIZE}");
        let response = self.net.send(json_request(&url)).await?.success()?;
        let data: ListResponse = parse_json(&response.text())?;
        Ok(page_of(&data, self.use_english_title()))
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

fn year_of(now_ms: i64) -> i32 {
    DateTime::<Utc>::from_timestamp_millis(now_ms).map_or(2026, |date| date.year())
}

fn json_request(url: &str) -> Request {
    Request::get(url).header("Accept", "application/json")
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(format!("parse json: {error}")))
}

fn page_of(response: &ListResponse, use_english: bool) -> MangasPage {
    let mangas: Vec<SManga> = response
        .data
        .iter()
        .map(|manga| manga.to_manga(use_english))
        .collect();
    MangasPage {
        has_next_page: i32::try_from(mangas.len()).unwrap_or(i32::MAX) >= PAGE_SIZE,
        mangas,
    }
}

impl MangaDto {
    fn to_manga(&self, use_english: bool) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(choose_title(
                use_english,
                &self.title,
                self.english_title.as_deref(),
                self.japanese_title.as_deref(),
            )),
            thumbnail_url: self
                .cover
                .as_ref()
                .map(|cover| format!("{IMG_API_URL}{cover}")),
            ..SManga::default()
        }
    }
}

fn choose_title(
    use_english: bool,
    raw: &str,
    english: Option<&str>,
    japanese: Option<&str>,
) -> String {
    let preferred = if use_english { english } else { japanese };
    preferred
        .filter(|title| !title.is_empty())
        .unwrap_or(raw)
        .to_owned()
}

impl MangaDetailsDto {
    fn to_manga(&self, use_english: bool) -> SManga {
        let title = choose_title(
            use_english,
            &self.title,
            self.english_title.as_deref(),
            self.japanese_title.as_deref(),
        );
        let alt_titles: Vec<String> = [
            Some(self.title.as_str()),
            self.english_title.as_deref(),
            self.japanese_title.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|candidate| *candidate != title)
        .map(str::to_owned)
        .collect();
        let links = vec![
            (
                "AniList",
                self.anilist_id
                    .map(|id| format!("https://anilist.co/manga/{id}")),
            ),
            (
                "MyAnimeList",
                self.mal_id
                    .map(|id| format!("https://myanimelist.net/manga/{id}")),
            ),
            (
                "MangaDex",
                self.mangadex_id
                    .as_ref()
                    .map(|id| format!("https://mangadex.org/title/{id}")),
            ),
        ];
        let parsed_genres = parse_string_list(self.genres.as_deref());
        let parsed_tags = parse_string_list(self.tags.as_deref());
        let type_name = self.manga_type.as_ref().and_then(|value| {
            value.chars().next().map(|first| {
                first.to_uppercase().collect::<String>() + value.get(1..).unwrap_or_default()
            })
        });
        let genre: Vec<String> = type_name
            .into_iter()
            .chain(parsed_genres)
            .chain(parsed_tags)
            .filter(|value| !value.is_empty())
            .collect();
        SManga {
            url: self.slug.clone(),
            title: Some(title),
            thumbnail_url: self
                .cover
                .as_ref()
                .map(|cover| format!("{IMG_API_URL}{cover}")),
            description: markdown_description(self.synopsis.as_deref(), &alt_titles, &links),
            alt_titles,
            original_language: self
                .manga_type
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            trackers: ext_common::metadata::parse_trackers(
                links.iter().filter_map(|(_, url)| url.as_deref()),
            ),
            external_links: links
                .into_iter()
                .filter_map(|(label, url)| {
                    url.map(|url| ext_common::api::ExternalLink {
                        label: label.into(),
                        url,
                        language: None,
                    })
                })
                .collect(),
            author: self
                .author
                .as_ref()
                .map(|author| author.replace(" & ", ", ")),
            artist: self
                .artist
                .as_ref()
                .map(|artist| artist.replace(" & ", ", ")),
            genre: Some(genre.join(", ")),
            genres: genre,
            status: status_of(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

fn parse_string_list(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn status_of(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn chapter_number_text(raw: Option<&str>) -> Option<String> {
    let number = raw?.parse::<f32>().ok()?;
    let mut text = number.to_string();
    if let Some(stripped) = text.strip_suffix(".0") {
        text = stripped.to_owned();
    }
    Some(format!("Ch. {text}"))
}

impl ChapterDto {
    fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let chapter = chapter_number_text(self.chapter_number.as_deref());
        let volume = self.volume.map(|volume| format!("Vol. {volume}"));
        let title = self
            .title
            .as_ref()
            .map(|title| unescape_entities(title).trim().to_owned());
        let parts: Vec<String> = [chapter, volume, title]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        let name = if parts.is_empty() {
            "Chapter".to_owned()
        } else {
            parts.join(" — ")
        };
        SChapter {
            url: format!("{manga_slug}/{}", self.id),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number
                    .as_deref()
                    .unwrap_or_default()
                    .parse::<f64>()
                    .unwrap_or(f64::NAN),
            )),
            volume: self.volume.map(|v| v.to_string()),
            scanlators: self
                .source_group_name
                .iter()
                .chain(self.source.iter())
                .take(1)
                .cloned()
                .collect(),
            scanlator: self
                .source_group_name
                .clone()
                .or_else(|| self.source.clone()),
            date_upload: parse_instant(self.published_at.as_deref()),
            ..SChapter::default()
        }
    }
}

const NAMED_ENTITIES: &[(&str, &str)] = &[
    ("amp", "&"),
    ("apos", "'"),
    ("bull", "•"),
    ("copy", "©"),
    ("deg", "°"),
    ("hellip", "…"),
    ("laquo", "«"),
    ("ldquo", "“"),
    ("lsquo", "‘"),
    ("lt", "<"),
    ("gt", ">"),
    ("mdash", "—"),
    ("middot", "·"),
    ("nbsp", " "),
    ("ndash", "–"),
    ("quot", "\""),
    ("raquo", "»"),
    ("rdquo", "”"),
    ("reg", "®"),
    ("rsquo", "’"),
    ("times", "×"),
    ("trade", "™"),
];

fn unescape_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if let Some((decoded, length)) = entity_at(tail) {
            out.push_str(&decoded);
            rest = &tail[length..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn entity_at(tail: &str) -> Option<(String, usize)> {
    let end = tail.find(';')?;
    let body = tail.get(1..end)?;
    let decoded = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        char::from_u32(u32::from_str_radix(hex, 16).ok()?)?.to_string()
    } else if let Some(decimal) = body.strip_prefix('#') {
        char::from_u32(decimal.parse::<u32>().ok()?)?.to_string()
    } else {
        NAMED_ENTITIES
            .iter()
            .find(|(name, _)| *name == body)
            .map(|(_, value)| (*value).to_owned())?
    };
    Some((decoded, end + 1))
}

fn markdown_description(
    synopsis: Option<&str>,
    alt_titles: &[String],
    links: &[(&str, Option<String>)],
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = synopsis
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(escape_markdown)
        .filter(|text| !text.trim().is_empty())
    {
        sections.push(text);
    }
    if let Some(list) = markdown_list(
        "Alternative Names",
        &alt_titles
            .iter()
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty())
            .map(|title| escape_markdown(&title))
            .collect::<Vec<_>>(),
    ) {
        sections.push(list);
    }
    let link_items: Vec<String> = links
        .iter()
        .filter_map(|(text, url)| {
            let url = url.as_ref().filter(|url| !url.trim().is_empty())?;
            Some(format!(
                "[{}]({})",
                escape_markdown(text),
                encode_markdown_url(url)
            ))
        })
        .collect();
    if let Some(list) = markdown_list("Links", &link_items) {
        sections.push(list);
    }
    let joined = sections.join("\n\n");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for item in items {
        if item.trim().is_empty() || lines.contains(item) {
            continue;
        }
        lines.push(item.clone());
    }
    if lines.is_empty() {
        return None;
    }
    let body = lines
        .iter()
        .map(|line| format!("- {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!("**{}:**\n{body}", escape_markdown(label)))
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn escape_markdown(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let escaped: String = line.chars().fold(
            String::with_capacity(line.len()),
            |mut escaped, character| {
                if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
                    escaped.push('\\');
                }
                escaped.push(character);
                escaped
            },
        );
        out.push_str(&escape_block_start(&escaped));
    }
    escape_backticks(&out)
}

fn escape_block_start(line: &str) -> String {
    if let Some(escaped) = escape_setext(line) {
        return escaped;
    }
    let bytes = line.as_bytes();
    let mut prefix = 0;
    while bytes.get(prefix) == Some(&b'#') {
        prefix += 1;
    }
    if (1..=6).contains(&prefix) && bytes.get(prefix).is_none_or(u8::is_ascii_whitespace) {
        return format!("\\{}", &line[..prefix]) + &line[prefix..];
    }
    let mut digits = 0;
    while bytes.get(digits).is_some_and(u8::is_ascii_digit) {
        digits += 1;
    }
    if (1..=9).contains(&digits)
        && let Some(byte) = bytes.get(digits)
        && matches!(byte, b'.' | b')')
        && bytes.get(digits + 1).is_none_or(u8::is_ascii_whitespace)
    {
        let (head, tail) = line.split_at(digits);
        return format!("{head}\\{}", &tail[..1]) + &tail[1..];
    }
    if let Some(byte) = bytes.first()
        && (matches!(byte, b'-' | b'+' | b'>') || (byte == &b'~' && line.starts_with("~~~")))
        && (byte == &b'>' || byte == &b'~' || bytes.get(1).is_none_or(u8::is_ascii_whitespace))
    {
        return format!("\\{line}");
    }
    line.to_owned()
}

fn escape_setext(line: &str) -> Option<String> {
    let first = line.chars().next()?;
    if !matches!(first, '-' | '=' | ':' | '|' | '~') {
        return None;
    }
    if !line.chars().all(|character| "-=:|~ \t".contains(character)) {
        return None;
    }
    Some(format!("\\{line}"))
}

fn escape_backticks(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, character) in raw.char_indices() {
        if character == '`' && raw[index + 1..].contains('`') {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn search_url(
    api_url: &str,
    page: i32,
    query: &str,
    changes: &[FilterChange],
) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{api_url}/search/advanced"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    pairs.push(("page".to_owned(), page.to_string()));
    pairs.push(("limit".to_owned(), PAGE_SIZE.to_string()));
    if !query.is_empty() {
        pairs.push(("title".to_owned(), query.to_owned()));
    }
    if checked(changes, 0) {
        pairs.push(("adult".to_owned(), "1".to_owned()));
    }
    let types = value_at(TYPE_VALUES, select_state(changes, 1));
    if !types.is_empty() {
        pairs.push(("types".to_owned(), types));
    }
    let statuses = value_at(STATUS_VALUES, select_state(changes, 2));
    if !statuses.is_empty() {
        pairs.push(("statuses".to_owned(), statuses));
    }
    let sort = value_at(SORT_VALUES, select_state(changes, 3));
    if !sort.is_empty() {
        pairs.push(("sort".to_owned(), sort));
    }
    let (min_year, max_year) = year_range(changes);
    if !min_year.is_empty() {
        pairs.push(("yearMin".to_owned(), min_year));
    }
    if !max_year.is_empty() {
        pairs.push(("yearMax".to_owned(), max_year));
    }
    let mut query_pairs = url.query_pairs_mut();
    for (key, value) in pairs {
        query_pairs.append_pair(&key, &value);
    }
    drop(query_pairs);
    Ok(url.to_string())
}

fn value_at(values: &[&str], index: usize) -> String {
    values
        .get(index)
        .map_or_else(String::new, |value| (*value).to_owned())
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn checked(changes: &[FilterChange], position: i32) -> bool {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.check_box_state)
        .unwrap_or(false)
}

fn year_range(changes: &[FilterChange]) -> (String, String) {
    let mut min = String::new();
    let mut max = String::new();
    for change in changes.iter().filter(|change| change.position == 4) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(text) = inner.text_state.as_ref()
        {
            match inner.position {
                0 => min.clone_from(text),
                1 => max.clone_from(text),
                _ => {}
            }
        }
    }
    (min, max)
}

fn filter_list(year: i32) -> Vec<Filter> {
    vec![
        Filter::CheckBox {
            name: "Include adult (18+)".to_owned(),
            default: false,
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: vec![
                "All".to_owned(),
                "Manga".to_owned(),
                "Manhwa".to_owned(),
                "Manhua".to_owned(),
                "Webtoon".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: vec![
                "All".to_owned(),
                "Ongoing".to_owned(),
                "Completed".to_owned(),
                "Hiatus".to_owned(),
                "Cancelled".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Sort".to_owned(),
            values: vec![
                "Popularity".to_owned(),
                "Score".to_owned(),
                "Latest chapter".to_owned(),
                "A–Z".to_owned(),
                "Newest added".to_owned(),
                "Oldest added".to_owned(),
            ],
            default: 0,
        },
        Filter::Group {
            name: format!("Year (1900-{year})"),
            filters: vec![
                Filter::Text {
                    name: "Min".to_owned(),
                    default: String::new(),
                },
                Filter::Text {
                    name: "Max".to_owned(),
                    default: String::new(),
                },
            ],
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[async_trait]
impl Source for Mangauno {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(self.year()))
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
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.title_language.lock()
        {
            *guard = text;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("list/popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list("list/latest", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(API_URL, page, query, filters)?;
        let response = self.net.send(json_request(&url)).await?.success()?;
        let data: ListResponse = parse_json(&response.text())?;
        Ok(page_of(&data, self.use_english_title()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}/manga/{}", API_URL, manga.url);
        let response = self.net.send(json_request(&url)).await?.success()?;
        let data: DetailsResponse = parse_json(&response.text())?;
        let mut details = data.manga.to_manga(self.use_english_title());
        details.initialized = true;
        let chapters = data
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&data.manga.slug))
            .collect();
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/m/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/r/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter.url.rsplit('/').next().unwrap_or_default();
        let url = format!("{API_URL}/chapter/{chapter_id}");
        let response = self.net.send(json_request(&url)).await?.success()?;
        let data: PageListResponse = parse_json(&response.text())?;
        Ok((0..data.chapter.page_count)
            .map(|index| Page {
                index,
                url: String::new(),
                image_url: Some(format!(
                    "{}/chapter/{chapter_id}/page/{}",
                    API_URL,
                    index + 1
                )),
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
    fn titles_prefer_the_requested_language() {
        assert_eq!(
            choose_title(true, "Raw", Some("English"), Some("Japanese")),
            "English"
        );
        assert_eq!(
            choose_title(false, "Raw", Some("English"), Some("Japanese")),
            "Japanese"
        );
        assert_eq!(choose_title(true, "Raw", Some(""), Some("Japanese")), "Raw");
        assert_eq!(choose_title(false, "Raw", None, None), "Raw");
    }

    #[test]
    fn chapter_names_join_their_parts_with_an_em_dash() {
        let chapter = ChapterDto {
            id: 818_128,
            chapter_number: Some("232.0000".to_owned()),
            volume: None,
            title: Some(" Thank You, Chainsaw Man ".to_owned()),
            source: Some("mangafire".to_owned()),
            source_group_name: None,
            published_at: Some("2026-03-25T00:00:00.000Z".to_owned()),
        };
        let parsed = chapter.to_schapter("chainsaw-man");
        assert_eq!(parsed.name, "Ch. 232 — Thank You, Chainsaw Man");
        assert_eq!(parsed.url, "chainsaw-man/818128");
        assert_eq!(parsed.scanlator.as_deref(), Some("mangafire"));
        assert_eq!(parsed.date_upload, 1_774_396_800_000);
        let bare = ChapterDto {
            chapter_number: None,
            title: None,
            volume: Some(2),
            ..chapter
        };
        assert_eq!(bare.to_schapter("slug").name, "Vol. 2");
    }

    #[test]
    fn markdown_escapes_line_starts_and_inline_syntax() {
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("> quote"), "\\> quote");
        assert_eq!(escape_markdown("### heading"), "\\### heading");
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
        assert_eq!(escape_markdown("   indented"), "indented");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("plain `tick` here"), "plain \\`tick` here");
    }

    #[test]
    fn descriptions_gain_alt_titles_and_links() {
        let links = vec![
            ("AniList", Some("https://anilist.co/manga/1".to_owned())),
            ("MyAnimeList", None),
        ];
        let description =
            markdown_description(Some("Sin"), &["Japanese".to_owned()], &links).unwrap();
        assert_eq!(
            description,
            "Sin\n\n**Alternative Names:**\n- Japanese\n\n**Links:**\n- [AniList](https://anilist.co/manga/1)"
        );
        assert_eq!(markdown_description(None, &[], &[]), None);
    }

    #[test]
    fn search_urls_put_the_query_before_the_filters() {
        let url = search_url("https://manga.uno/api", 1, "love", &[]).unwrap();
        assert_eq!(
            url,
            "https://manga.uno/api/search/advanced?page=1&limit=24&title=love&sort=popularity"
        );
        let types = [FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url("https://manga.uno/api", 1, "", &types).unwrap(),
            "https://manga.uno/api/search/advanced?page=1&limit=24&types=manga&sort=popularity"
        );
    }

    #[test]
    fn page_counts_a_twenty_four_entry_page_as_more() {
        let data = ListResponse {
            data: (0..24)
                .map(|index| MangaDto {
                    slug: format!("slug-{index}"),
                    english_title: None,
                    japanese_title: None,
                    title: format!("Title {index}"),
                    cover: Some("/covers/x.webp".to_owned()),
                })
                .collect(),
        };
        let page = page_of(&data, true);
        assert!(page.has_next_page);
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://xz7.fstr-cdn.com/covers/x.webp")
        );
    }

    #[test]
    fn entity_unescaping_handles_numeric_references() {
        assert_eq!(unescape_entities("A &#39;B&#39; &amp; C"), "A 'B' & C");
    }

    #[test]
    fn string_lists_parse_from_json_text() {
        assert_eq!(
            parse_string_list(Some("[\"Action\",\"Comedy\"]")),
            vec!["Action".to_owned(), "Comedy".to_owned()]
        );
        assert_eq!(parse_string_list(Some("not json")), Vec::<String>::new());
        assert_eq!(parse_string_list(None), Vec::<String>::new());
    }

    #[test]
    fn details_map_to_a_manga() {
        let details = MangaDetailsDto {
            slug: "chainsaw-man".to_owned(),
            english_title: Some("Chainsaw Man".to_owned()),
            japanese_title: Some("チェンソーマン".to_owned()),
            title: "Chainsaw Man".to_owned(),
            cover: Some("/covers/chainsaw-man.webp".to_owned()),
            synopsis: Some("Synopsis".to_owned()),
            author: Some("A & B".to_owned()),
            artist: None,
            genres: Some("[\"Action\"]".to_owned()),
            tags: Some("[\"Gore\"]".to_owned()),
            status: Some("COMPLETED".to_owned()),
            manga_type: Some("manga".to_owned()),
            anilist_id: None,
            mal_id: None,
            mangadex_id: None,
        };
        let manga = details.to_manga(true);
        assert_eq!(manga.title.as_deref(), Some("Chainsaw Man"));
        assert_eq!(manga.author.as_deref(), Some("A, B"));
        assert_eq!(manga.genre.as_deref(), Some("Manga, Action, Gore"));
        assert_eq!(manga.status, 2);
        assert_eq!(manga.artist, None);
        assert_eq!(
            manga.description.as_deref(),
            Some("Synopsis\n\n**Alternative Names:**\n- チェンソーマン")
        );
    }

    #[test]
    fn the_year_group_uses_the_injected_clock() {
        assert_eq!(year_of(1_796_586_526_123), 2026);
    }
}
