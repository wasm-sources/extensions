#[cfg(target_arch = "wasm32")]
mod wasm;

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
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use unicode_general_category::{GeneralCategory, get_general_category};
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.oriyami.com/api";
const BASE_URL: &str = "https://oriyami.com";
const SOURCE_ID: i64 = 3_786_594_066_286_839_843;
const PAGE_SIZE: &str = "18";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const TYPE_PATHS: &[&str] = &["manga", "manhwa", "manhua", "digital-comic"];

const SORTS: &[(&str, Option<&str>)] = &[
    ("Alphabetical", None),
    ("Trending", Some("trending")),
    ("Popular", Some("popularity")),
    ("Latest", Some("latest_updates")),
    ("Top Rated", Some("rating")),
    ("Most Followed", Some("followers")),
    ("Most Chapters", Some("chapters")),
    ("Release Year", Some("release_date")),
];

#[derive(Deserialize)]
struct PagedList {
    results: Vec<MangaItem>,
    #[serde(rename = "has_next")]
    has_next: bool,
}

#[derive(Deserialize)]
struct BrowseList {
    results: Vec<MangaItem>,
    next: Option<String>,
}

#[derive(Deserialize)]
struct MangaItem {
    title: String,
    slug: String,
    #[serde(rename = "type")]
    manga_type: String,
    #[serde(rename = "cover_url")]
    cover_url: Option<String>,
    status: Option<String>,
    genres: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct MangaDetails {
    title: String,
    slug: String,
    #[serde(rename = "type")]
    manga_type: String,
    mangakas: Vec<String>,
    #[serde(rename = "alternative_names")]
    alternative_names: Vec<String>,
    synopsis: Option<String>,
    #[serde(rename = "cover_url")]
    cover_url: Option<String>,
    genres: Vec<String>,
    status: Option<String>,
    demographic: Option<String>,
    #[serde(rename = "release_year")]
    release_year: Option<i32>,
    #[serde(rename = "has_anime_adaptation")]
    has_anime_adaptation: bool,
    #[serde(rename = "avg_rating")]
    avg_rating: f64,
    #[serde(rename = "rating_count")]
    rating_count: i32,
    sources: Vec<TrackerLink>,
    scans: Vec<Scan>,
}

#[derive(Deserialize)]
struct TrackerLink {
    #[serde(rename = "site_label")]
    label: String,
    url: String,
}

#[derive(Deserialize)]
struct Scan {
    number: String,
    kind: String,
    #[serde(rename = "created_at")]
    created_at: String,
    #[serde(rename = "published_at")]
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct ChapterPages {
    pages: Vec<PageImage>,
}

#[derive(Deserialize)]
struct PageImage {
    #[serde(rename = "image_url")]
    image_url: String,
}

pub struct OriYami {
    info: SourceInfo,
    net: Net,
}

impl OriYami {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "OriYami".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("OriYami ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_paged_list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{API_URL}/mangas/{path}/?page={page}&page_size={PAGE_SIZE}");
        let list: PagedList = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: list.results.iter().map(manga_item).collect(),
            has_next_page: list.has_next,
        })
    }

    async fn fetch_details(&self, slug: &str) -> Result<MangaDetails, SourceError> {
        let url = format!("{API_URL}/mangas/{}/", path_segment(slug));
        self.get_json(url).await
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if !matches!(segments.as_slice(), [kind,slug,..] if TYPE_PATHS.contains(kind) && !slug.is_empty())
        {
            return Ok(None);
        }
        let details = self
            .fetch_details(segments.get(1).ok_or(SourceError::NotFound)?)
            .await?;
        let mut manga = details_manga(&details);
        manga.initialized = true;
        Ok(Some(manga))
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

fn manga_item(item: &MangaItem) -> SManga {
    let genre = item.genres.as_ref().map(|genres| {
        [item.manga_type.clone()]
            .into_iter()
            .chain(genres.iter().cloned())
            .fold(Vec::new(), |mut out: Vec<String>, value| {
                if !out.contains(&value) {
                    out.push(value);
                }
                out
            })
            .join(", ")
    });
    SManga {
        url: item.slug.clone(),
        title: Some(item.title.clone()),
        thumbnail_url: item.cover_url.clone(),
        genre,
        status: parse_status(item.status.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: memo([("type", item.manga_type.as_str())]),
        ..SManga::default()
    }
}

fn details_manga(details: &MangaDetails) -> SManga {
    let mut combined = vec![details.manga_type.clone()];
    if let Some(demographic) = &details.demographic {
        combined.push(demographic.clone());
    }
    combined.extend(details.genres.iter().cloned());
    let mut genre: Vec<String> = Vec::new();
    for value in combined {
        if !genre.contains(&value) {
            genre.push(value);
        }
    }
    SManga {
        url: details.slug.clone(),
        title: Some(details.title.clone()),
        thumbnail_url: details.cover_url.clone(),
        extra_info: [("Year", details.release_year.map(|v| v.to_string()))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        alt_titles: details
            .alternative_names
            .iter()
            .map(|name| capitalize_words(collapse_whitespace(name).trim()))
            .collect(),
        external_links: details
            .sources
            .iter()
            .map(|s| ext_common::api::ExternalLink {
                label: s.label.clone(),
                url: s.url.clone(),
                language: None,
            })
            .collect(),
        rating: if details.rating_count > 0 {
            ext_common::metadata::rating_from_scale(
                details.avg_rating,
                5.0,
                Some(details.rating_count),
            )
        } else {
            None
        },
        original_language: ext_common::metadata::comic_type_language(&details.manga_type)
            .map(str::to_owned),
        description: description(details),
        author: if details.mangakas.is_empty() {
            None
        } else {
            Some(details.mangakas.join(", "))
        },
        genre: Some(genre.join(", ")),
        status: parse_status(details.status.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: memo([("type", details.manga_type.as_str())]),
        artist: None,
        ..Default::default()
    }
}

fn description(details: &MangaDetails) -> Option<String> {
    let mut info: Vec<String> = Vec::new();
    if details.rating_count > 0 {
        info.push(format!(
            "★ {:.1} ({})",
            details.avg_rating, details.rating_count
        ));
    }
    if let Some(year) = details.release_year {
        info.push(year.to_string());
    }
    if details.has_anime_adaptation {
        info.push("Has anime".to_owned());
    }
    let mut out = String::new();
    if !info.is_empty() {
        out.push_str(&info.join(" · "));
        out.push_str("\n\n");
    }
    if let Some(synopsis) = &details.synopsis {
        out.push_str(synopsis.trim());
        out.push_str("\n\n");
    }
    let alt_names: Vec<String> = details
        .alternative_names
        .iter()
        .map(|name| capitalize_words(collapse_whitespace(name).trim()))
        .filter(|name| !name.is_empty())
        .collect();
    if !alt_names.is_empty() {
        out.push_str("**Alternative names:**\n");
        for name in &alt_names {
            out.push_str("- ");
            out.push_str(name);
            out.push('\n');
        }
        out.push('\n');
    }
    if !details.sources.is_empty() {
        out.push_str("**Links:**\n");
        for source in &details.sources {
            let _formatted = writeln!(out, "- [{}]({})", source.label, source.url);
        }
    }
    let out = out.trim().to_owned();
    if out.is_empty() { None } else { Some(out) }
}

fn scan_chapter(scan: &Scan, slug: &str, manga_type: &str) -> SChapter {
    SChapter {
        url: format!("{slug}/{}-{}", scan.kind.to_lowercase(), scan.number),
        name: format!("{} {}", scan.kind, scan.number),
        chapter_number: -1.0,
        scanlator: None,
        date_upload: parse_date(scan.published_at.as_deref().unwrap_or(&scan.created_at)),
        memo: memo([
            ("type", manga_type),
            ("slug", slug),
            ("number", scan.number.as_str()),
        ]),
        ..Default::default()
    }
}

fn parse_date(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        Some("Hiatus") => 6,
        Some("Cancelled") => 5,
        _ => 0,
    }
}

fn is_java_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

fn collapse_whitespace(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_space = false;
    for ch in value.chars() {
        if is_java_space(ch) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn is_word_part(ch: char) -> bool {
    ch.is_alphanumeric()
        || matches!(ch, '\'' | '’')
        || get_general_category(ch) == GeneralCategory::NonspacingMark
}

fn capitalize_words(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    for (index, ch) in chars.iter().enumerate() {
        let start = index == 0 || !chars.get(index - 1).is_some_and(|prev| is_word_part(*prev));
        if ch.is_lowercase() && start {
            out.extend(ch.to_uppercase());
        } else {
            out.push(*ch);
        }
    }
    out
}

fn memo<const N: usize>(entries: [(&str, &str); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())))
        .collect()
}

fn type_path(memo: &Map<String, Value>) -> &'static str {
    match memo.get("type").and_then(Value::as_str) {
        Some("Manhwa") => "manhwa",
        Some("Manhua") => "manhua",
        Some("Digital Comic") => "digital-comic",
        _ => "manga",
    }
}

fn sort_value(state: usize) -> Option<&'static str> {
    SORTS.get(state).and_then(|(_, value)| *value)
}

fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
    let mut url = format!("{API_URL}/mangas/browse/?");
    let mut params: Vec<String> = Vec::new();
    if !query.trim().is_empty() {
        params.push(format!("q={}", query_component(query.trim())));
    }
    let sort_state = filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(2);
    if let Some(sort) = sort_value(sort_state) {
        params.push(format!("sort={}", query_component(sort)));
    }
    let anime_state = filters
        .iter()
        .rev()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    match anime_state {
        1 => params.push("has_anime_adaptation=1".to_owned()),
        2 => params.push("has_anime_adaptation=0".to_owned()),
        _ => {}
    }
    params.push(format!("page={page}"));
    params.push(format!("page_size={PAGE_SIZE}"));
    url.push_str(&params.join("&"));
    url
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'+' | b'%' => {
                push_encoded(&mut out, byte);
            }
            0x00..=0x1f | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' '
            | b'"'
            | b'<'
            | b'>'
            | b'^'
            | b'`'
            | b'{'
            | b'}'
            | b'|'
            | b'/'
            | b'\\'
            | b'?'
            | b'#'
            | b'+'
            | b'%'
            | 0x00..=0x1f
            | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn push_encoded(out: &mut String, byte: u8) {
    out.push('%');
    let _formatted = std::fmt::Write::write_fmt(out, format_args!("{byte:02X}"));
}

#[async_trait]
impl Source for OriYami {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 2,
            },
            Filter::Select {
                name: "Anime adaptation".to_owned(),
                values: ["All", "Has anime", "No anime"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.fetch_paged_list("popular-list", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_paged_list("recently-updated", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let manga = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        let list: BrowseList = self.get_json(search_url(page, query, filters)).await?;
        Ok(MangasPage {
            mangas: list.results.iter().map(manga_item).collect(),
            has_next_page: list.next.is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = self.fetch_details(&manga.url).await?;
        let mut updated = details_manga(&details);
        updated.initialized = true;
        let chapters = details
            .scans
            .iter()
            .rev()
            .map(|scan| scan_chapter(scan, &details.slug, &details.manga_type))
            .collect();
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
        let manga_url =
            manga.map(|manga| format!("{BASE_URL}/{}/{}", type_path(&manga.memo), manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/{}/{}",
                    type_path(&chapter.memo),
                    chapter.url
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter
            .memo
            .get("slug")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("slug manquant".to_owned()))?;
        let number = chapter
            .memo
            .get("number")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("number manquant".to_owned()))?;
        let url = format!(
            "{API_URL}/mangas/{}/chapters/{}/",
            path_segment(slug),
            path_segment(number)
        );
        let pages: ChapterPages = self.get_json(url).await?;
        Ok(pages
            .pages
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
            .ok_or_else(|| SourceError::Other("Page has no image url".to_owned()))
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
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
    fn builds_search_urls_from_the_filter_state() {
        assert_eq!(
            search_url(1, "love", &[]),
            "https://api.oriyami.com/api/mangas/browse/?q=love&sort=popularity&page=1&page_size=18"
        );
        assert_eq!(
            search_url(1, "", &[]),
            "https://api.oriyami.com/api/mangas/browse/?sort=popularity&page=1&page_size=18"
        );
        let alphabetical = FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        };
        assert_eq!(
            search_url(1, "", &[alphabetical]),
            "https://api.oriyami.com/api/mangas/browse/?page=1&page_size=18"
        );
    }

    #[test]
    fn encodes_path_segments_like_okhttp() {
        assert_eq!(path_segment("daily-chaldea"), "daily-chaldea");
        assert_eq!(path_segment("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(path_segment("a b"), "a%20b");
    }

    #[test]
    fn maps_type_paths() {
        assert_eq!(type_path(&memo([("type", "Manhwa")])), "manhwa");
        assert_eq!(type_path(&memo([("type", "Manhua")])), "manhua");
        assert_eq!(
            type_path(&memo([("type", "Digital Comic")])),
            "digital-comic"
        );
        assert_eq!(type_path(&memo([("type", "Manga")])), "manga");
        assert_eq!(type_path(&Map::new()), "manga");
    }

    #[test]
    fn capitalizes_each_word_like_the_site() {
        assert_eq!(
            capitalize_words("the general's secret crush"),
            "The General's Secret Crush"
        );
        assert_eq!(capitalize_words("l'été  dernier"), "L'été  Dernier");
        assert_eq!(capitalize_words("3 days of summer"), "3 Days Of Summer");
    }

    #[test]
    fn collapses_java_whitespace_to_single_spaces() {
        assert_eq!(collapse_whitespace("a \n\t b\u{b}c"), "a b c");
        assert_eq!(collapse_whitespace("  x  "), " x ");
        assert_eq!(collapse_whitespace("a\u{a0}b"), "a\u{a0}b");
    }
}
