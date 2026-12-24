#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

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

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://paradisescans.com";
const SOURCE_ID: i64 = 5_928_300_995_303_689_257;
const PREF_SHOW_LOCKED_CHAP: &str = "pref_show_locked_chap";
const SUMMARY_ON: &str = "Locked chapters will be shown in the chapter list";
const SUMMARY_OFF: &str = "Locked chapters will be hidden from the chapter list";

const SORT_VALUES: &[(&str, &str)] = &[
    ("Latest updates", "latest_chapter"),
    ("Popular", "sales"),
    ("Newest series", "created_at"),
    ("Highest rated", "rating"),
    ("Title A–Z", "title"),
];

const STATUS_VALUES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];

const TYPE_VALUES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga / Manhwa", "manga"),
    ("Novels", "novel"),
];

const GENRES: &[&str] = &[
    "Action",
    "Adult",
    "Adventure",
    "Campus",
    "Comedy",
    "Contemporary",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Historical",
    "Mature",
    "Mystery",
    "Omegaverse",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Seinen",
    "Shounen Ai",
    "Smut",
    "Supernatural",
    "Webtoons",
    "Workplace",
    "Yaoi",
];

#[derive(Deserialize)]
struct ParadiseApiResponse {
    #[serde(default)]
    data: Vec<SeriesDto>,
    meta: Option<MetaDto>,
}

#[derive(Deserialize)]
struct MetaDto {
    #[serde(default = "default_page")]
    current_page: i32,
    #[serde(default = "default_page")]
    last_page: i32,
}

const fn default_page() -> i32 {
    1
}

#[derive(Deserialize)]
struct SeriesDto {
    title: String,
    slug: String,
    #[serde(rename = "cover_url")]
    cover_url: Option<String>,
    description: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    status: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    number: Option<f64>,
    title: Option<String>,
    price: Option<i32>,
    #[serde(rename = "is_premium", default)]
    is_premium: bool,
    #[serde(rename = "early_access", default)]
    early_access: bool,
    #[serde(rename = "early_locked", default)]
    early_locked: bool,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct PageDto {
    #[serde(rename = "page_number")]
    page_number: i32,
    #[serde(rename = "image_url")]
    image_url: String,
}

pub struct Paradisescans {
    info: SourceInfo,
    net: Net,
    show_locked_chapters: Mutex<bool>,
}

impl Paradisescans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Paradise Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Paradise Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_locked_chapters: Mutex::new(false),
        }
    }

    fn show_locked_chapters(&self) -> bool {
        self.show_locked_chapters.lock().is_ok_and(|guard| *guard)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let current = self.show_locked_chapters();
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED_CHAP.to_owned()),
            title: Some("Show locked chapters".to_owned()),
            summary: Some(if current { SUMMARY_ON } else { SUMMARY_OFF }.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    async fn get_mangas_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let result: ParadiseApiResponse = self.get_json(url).await?;
        let mangas = result
            .data
            .into_iter()
            .map(|series| SManga {
                url: format!("/series/{}", series.slug),
                title: Some(series.title),
                thumbnail_url: series.cover_url.map(absolute_url),
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..SManga::default()
            })
            .collect();
        let current_page = result.meta.as_ref().map_or(1, |meta| meta.current_page);
        let last_page = result.meta.as_ref().map_or(1, |meta| meta.last_page);
        Ok(MangasPage {
            mangas,
            has_next_page: current_page < last_page,
        })
    }

    async fn get_manga_details(&self, manga: SManga) -> Result<SManga, SourceError> {
        let slug = manga
            .url
            .trim_start_matches("/series/")
            .trim_end_matches('/');
        let series: SeriesDto = self
            .get_json(format!("{BASE_URL}/api/series/{slug}"))
            .await?;
        let artist = series.artist.or_else(|| series.author.clone());
        Ok(SManga {
            title: Some(series.title),
            thumbnail_url: series.cover_url.map(absolute_url),
            description: series.description,
            author: series.author,
            artist,
            genre: Some(series.genres.join(", ")),
            status: series.status.as_deref().map_or(0, status_code),
            ..manga
        })
    }

    async fn get_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let slug = manga
            .url
            .trim_start_matches("/series/")
            .trim_end_matches('/');
        let chapters: Vec<ChapterDto> = self
            .get_json(format!("{BASE_URL}/api/series/{slug}/chapters"))
            .await?;
        let show_locked = self.show_locked_chapters();
        let mut chapters: Vec<SChapter> = chapters
            .into_iter()
            .filter(|chapter| {
                let locked = chapter.price.is_some_and(|price| price > 0)
                    || chapter.is_premium
                    || chapter.early_access
                    || chapter.early_locked;
                show_locked || !locked
            })
            .map(|chapter| chapter_to_schapter(&chapter, slug))
            .collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(chapters)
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

fn chapter_to_schapter(chapter: &ChapterDto, slug: &str) -> SChapter {
    let number = chapter.number.map(format_number);
    let url = number.as_ref().map_or_else(
        || chapter.id.clone(),
        |number| format!("/series/{slug}/chapter/{number}"),
    );
    let name = number.as_ref().map_or_else(
        || {
            chapter
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "Chapter".to_owned())
        },
        |number| {
            let title = chapter.title.as_deref().unwrap_or_default();
            if title.trim().is_empty() || title == number {
                format!("Chapter {number}")
            } else if title.to_lowercase().starts_with("chapter") {
                title.to_owned()
            } else {
                format!("Chapter {number} - {title}")
            }
        },
    );
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::String(chapter.id.clone()));
    SChapter {
        url,
        name,
        chapter_number: chapter.number.map_or(-1.0, number_of),
        scanlator: None,
        date_upload: chapter
            .created_at
            .as_deref()
            .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
            .map_or(0, |date| date.timestamp_millis()),
        memo,
        ..Default::default()
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn number_of(number: f64) -> f32 {
    number as f32
}

fn format_number(number: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the integral branch of the original's formatNumber"
    )]
    if number % 1.0 == 0.0 {
        (number as i32).to_string()
    } else {
        number.to_string()
    }
}

fn status_code(status: &str) -> i32 {
    match status.to_lowercase().as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "hiatus" => 6,
        "cancelled" => 5,
        _ => 0,
    }
}

fn absolute_url(url: String) -> String {
    url::Url::parse(BASE_URL)
        .ok()
        .and_then(|base| base.join(&url).ok())
        .map_or(url, |joined| joined.to_string())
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

fn push_encoded(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(char::from(HEX[usize::from(byte >> 4)]));
    out.push(char::from(HEX[usize::from(byte & 0x0f)]));
}

fn select_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn selected_genres(changes: &[FilterChange]) -> Vec<String> {
    changes
        .iter()
        .filter(|change| change.position == 3)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|inner| inner.check_box_state == Some(true))
        .filter_map(|inner| usize::try_from(inner.position).ok())
        .filter_map(|index| GENRES.get(index).map(|name| (*name).to_owned()))
        .collect()
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
    let mut url = format!("{BASE_URL}/api/series?per_page=12&page={page}");
    if !query.trim().is_empty() {
        url.push_str("&q=");
        url.push_str(&query_component(query.trim()));
    }
    let sort = select_state(changes, 0).unwrap_or(0);
    if let Some((_, value)) = SORT_VALUES.get(sort) {
        url.push_str("&sort=");
        url.push_str(value);
        if *value == "title" {
            url.push_str("&dir=asc");
        } else if matches!(*value, "sales" | "created_at" | "rating") {
            url.push_str("&dir=desc");
        }
    }
    if let Some((_, value)) = STATUS_VALUES.get(select_state(changes, 1).unwrap_or(0))
        && !value.is_empty()
    {
        url.push_str("&status=");
        url.push_str(value);
    }
    if let Some((_, value)) = TYPE_VALUES.get(select_state(changes, 2).unwrap_or(0))
        && !value.is_empty()
    {
        url.push_str("&type=");
        url.push_str(value);
    }
    let genres = selected_genres(changes);
    if !genres.is_empty() {
        url.push_str("&genres=");
        url.push_str(&query_component(&genres.join(",")));
    }
    url
}

#[async_trait]
impl Source for Paradisescans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Format".to_owned(),
                values: TYPE_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|name| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.show_locked_chapters.lock()
        {
            *guard = value;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_mangas_page(format!(
            "{BASE_URL}/api/series?sort=sales&dir=desc&per_page=12&page={page}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_mangas_page(format!(
            "{BASE_URL}/api/series?sort=latest_chapter&per_page=12&page={page}"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_mangas_page(search_url(page, query, filters)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = if fetch_details {
            self.get_manga_details(manga).await?
        } else {
            manga
        };
        manga.initialized = true;
        let chapters = if fetch_chapters {
            self.get_chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter
            .memo
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh Chapter List".to_owned()))?;
        let mut pages: Vec<PageDto> = self
            .get_json(format!("{BASE_URL}/api/chapters/{chapter_id}/pages"))
            .await?;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(absolute_url(page.image_url)),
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
            let _ = progress.send(100).await;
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
    fn formats_integral_numbers_without_a_fraction() {
        assert_eq!(format_number(43.0), "43");
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(43.5), "43.5");
    }

    #[test]
    fn encodes_query_components_like_okhttp() {
        assert_eq!(query_component("love"), "love");
        assert_eq!(query_component("a b"), "a+b");
        assert_eq!(query_component("a&b=c"), "a%26b%3Dc");
        assert_eq!(query_component("Shounen Ai"), "Shounen+Ai");
        assert_eq!(query_component("A–Z"), "A%E2%80%93Z");
        assert_eq!(query_component("100%"), "100%25");
    }

    #[test]
    fn maps_status_names() {
        assert_eq!(status_code("Ongoing"), 1);
        assert_eq!(status_code("completed"), 2);
        assert_eq!(status_code("hiatus"), 6);
        assert_eq!(status_code("cancelled"), 5);
        assert_eq!(status_code("dropped"), 0);
    }

    #[test]
    fn builds_search_urls_with_default_filters() {
        assert_eq!(
            search_url(1, "love", &[]),
            "https://paradisescans.com/api/series?per_page=12&page=1&q=love&sort=latest_chapter"
        );
        assert_eq!(
            search_url(
                2,
                "",
                &[FilterChange {
                    position: 0,
                    select_state: Some(4),
                    ..FilterChange::default()
                }]
            ),
            "https://paradisescans.com/api/series?per_page=12&page=2&sort=title&dir=asc"
        );
    }
}
