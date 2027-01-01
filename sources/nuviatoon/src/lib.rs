#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nuviatoon.org";
const SOURCE_ID: i64 = 9_071_935_154_458_913_856;
const PAGE_SIZE: i32 = 18;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PREF_HIDE_LOCKED_CHAPTERS: &str = "pref_hide_locked_chapters";

const SORTS: [(&str, &str); 4] = [
    ("Popular", "popular"),
    ("Top rated", "rating"),
    ("Latest", "newest"),
    ("A-Z", "alphabetical"),
];

const STATUSES: [(&str, &str); 4] = [
    ("All", ""),
    ("Ongoing", "ONGOING"),
    ("Completed", "COMPLETED"),
    ("Hiatus", "HIATUS"),
];

const TYPES: [(&str, &str); 5] = [
    ("All", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
    ("Webtoon", "WEBTOON"),
];

const RATINGS: [(&str, &str); 3] = [("Any", ""), ("4★ and up", "4"), ("3★ and up", "3")];

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const DROPPED: i32 = 7;
const ON_HIATUS: i32 = 6;

struct Prefs {
    hide_locked_chapters: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            hide_locked_chapters: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicsResponse {
    data: Vec<ComicDto>,
    meta: PageMeta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageMeta {
    page: i32,
    total_pages: i32,
}

impl PageMeta {
    fn has_next_page(&self) -> bool {
        self.page < self.total_pages
    }
}

#[derive(Deserialize)]
struct DetailResponse {
    data: ComicDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComicDto {
    slug: String,
    title: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    cover_thumb_url: Option<String>,
    cover_url: Option<String>,
    description: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    series_status: Option<String>,
    genres: Option<Vec<GenreDto>>,
    chapters: Option<Vec<ChapterDto>>,
    alt_titles: Option<Vec<String>>,
    rating_avg: Option<f64>,
    #[serde(default)]
    rating_count: i32,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct GenresResponse {
    data: Vec<GenreOptionDto>,
}

#[derive(Deserialize)]
struct GenreOptionDto {
    slug: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: String,
    title: Option<String>,
    number: Option<f64>,
    published_at: Option<String>,
    #[serde(default)]
    price_coins: i32,
}

impl ChapterDto {
    fn is_locked(&self) -> bool {
        self.price_coins > 0
    }

    fn to_schapter(&self, slug: &str) -> SChapter {
        let number_string = self.number.map_or_else(String::new, number_text);
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(
                || format!("Chapter {number_string}").trim().to_owned(),
                str::to_owned,
            );

        let mut memo = Map::new();
        memo.insert(
            "chapterId".to_owned(),
            serde_json::Value::String(self.id.clone()),
        );
        SChapter {
            url: format!("{slug}/chapter/{number_string}"),
            name,
            number: self.number.map(|n| n.to_string()),
            content_access: if self.is_locked() {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter_number field requires f32 alongside the full precision number"
            )]
            chapter_number: self.number.unwrap_or(-1.0) as f32,
            scanlator: None,
            date_upload: self.published_at.as_deref().map_or(0, parse_instant),
            memo,
            ..Default::default()
        }
    }
}

impl ComicDto {
    fn to_smanga(&self, initialized: bool) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .clone()
                .or_else(|| self.cover_thumb_url.clone()),
            author: self.author.clone(),
            artist: self.artist.clone(),
            rating: self
                .rating_avg
                .filter(|_| self.rating_count > 0)
                .and_then(|v| {
                    ext_common::metadata::rating_from_scale(v, 5., Some(self.rating_count))
                }),
            alt_titles: self.alt_titles.clone().unwrap_or_default(),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            description: self.build_description(),
            genre: self.build_genre(),
            status: parse_status(self.series_status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized,
            ..SManga::default()
        }
    }

    fn build_description(&self) -> Option<String> {
        let mut description = String::new();
        if self.rating_count > 0
            && let Some(avg) = self.rating_avg
        {
            description.push_str("Rating: ");
            description.push_str(&format_rating(avg));
            description.push_str("/5 (");
            description.push_str(&self.rating_count.to_string());
            description.push_str(" ratings)\n\n");
        }
        if let Some(text) = &self.description {
            description.push_str(text);
        }
        if let Some(alt_titles) = &self.alt_titles
            && !alt_titles.is_empty()
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Associated Name(s):\n");
            for alt_title in alt_titles {
                description.push_str("- ");
                description.push_str(alt_title);
                description.push('\n');
            }
        }
        let trimmed = description.trim().to_owned();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    fn build_genre(&self) -> Option<String> {
        let mut names: Vec<String> = Vec::new();
        if let Some(kind) = &self.kind {
            names.push(kind.to_lowercase());
        }
        if let Some(genres) = &self.genres {
            names.extend(genres.iter().map(|genre| genre.name.clone()));
        }
        let joined = names
            .iter()
            .map(|name| to_title_case(name))
            .collect::<Vec<_>>()
            .join(", ");
        (!joined.is_empty()).then_some(joined)
    }

    fn to_schapters(&self, hide_locked: bool) -> Vec<SChapter> {
        self.chapters
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|chapter| !(hide_locked && chapter.is_locked()))
            .map(|chapter| chapter.to_schapter(&self.slug))
            .collect()
    }
}

#[derive(Deserialize)]
struct ContentResponse {
    data: ContentDto,
}

#[derive(Deserialize)]
struct ContentDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    index: i32,
    url: String,
}

pub struct Nuviatoon {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl Nuviatoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nuvia Toon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Nuvia Toon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs::default()),
            genres: Mutex::new(None),
        }
    }

    fn hide_locked_chapters(&self) -> bool {
        self.prefs
            .lock()
            .map_or(true, |prefs| prefs.hide_locked_chapters)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<(String, String)>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("Accept", "application/json"))
            .await?
            .success()
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let response = self.get(&format!("{BASE_URL}/api/genres")).await?;
        let dto: GenresResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let genres: Vec<(String, String)> = dto
            .data
            .iter()
            .map(|genre| (to_title_case(&genre.name), genre.slug.clone()))
            .collect();
        self.store_genres(genres.clone());
        Ok(genres)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED_CHAPTERS.to_owned()),
            title: Some("Hide locked chapters".to_owned()),
            summary: Some("Hides chapters that require coins to unlock".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked_chapters()),
            default: true,
        }]
    }

    fn comics_url(
        page: i32,
        query: Option<&str>,
        sort: &str,
        pairs: &[(&str, String)],
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/comics"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut query_pairs = url.query_pairs_mut();
            query_pairs.append_pair("page", &page.to_string());
            query_pairs.append_pair("pageSize", &PAGE_SIZE.to_string());
            if let Some(query) = query.filter(|query| !query.is_empty()) {
                query_pairs.append_pair("q", query);
            }
            for (key, value) in pairs {
                query_pairs.append_pair(key, value);
            }
            query_pairs.append_pair("sort", sort);
        }
        Ok(url)
    }

    async fn fetch_comics(
        &self,
        page: i32,
        query: Option<&str>,
        sort: &str,
        pairs: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::comics_url(page, query, sort, pairs)?;
        let response = self.get(url.as_str()).await?;
        let dto: ComicsResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: dto
                .data
                .iter()
                .map(|comic| comic.to_smanga(false))
                .collect(),
            has_next_page: dto.meta.has_next_page(),
        })
    }
}

fn selected(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn option_value(options: &[(&'static str, &'static str)], state: usize) -> Option<&'static str> {
    options.get(state).map(|(_, value)| *value)
}

fn build_filters(genres: &[(String, String)]) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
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
    ];
    if !genres.is_empty() {
        let mut values = vec!["All".to_owned()];
        values.extend(genres.iter().map(|(name, _)| name.clone()));
        filters.push(Filter::Select {
            name: "Genre".to_owned(),
            values,
            default: 0,
        });
    }
    filters.push(Filter::Select {
        name: "Type".to_owned(),
        values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    });
    filters.push(Filter::Select {
        name: "Rating".to_owned(),
        values: RATINGS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });
    filters
}

fn search_pairs(
    filters: &[FilterChange],
    genres: &[(String, String)],
    sort: &mut &'static str,
) -> Vec<(&'static str, String)> {
    let has_genre = !genres.is_empty();
    *sort = selected(filters, 0)
        .and_then(|state| option_value(&SORTS, state))
        .unwrap_or("popular");
    let mut pairs = Vec::new();
    let status = selected(filters, 1).and_then(|state| option_value(&STATUSES, state));
    if let Some(status) = status.filter(|value| !value.is_empty()) {
        pairs.push(("status", status.to_owned()));
    }
    if has_genre
        && let Some(state) = selected(filters, 2)
        && let Some((_, slug)) = state.checked_sub(1).and_then(|index| genres.get(index))
    {
        pairs.push(("genre", slug.clone()));
    }
    let type_position = if has_genre { 3 } else { 2 };
    let kind = selected(filters, type_position).and_then(|state| option_value(&TYPES, state));
    if let Some(kind) = kind.filter(|value| !value.is_empty()) {
        pairs.push(("type", kind.to_owned()));
    }
    let rating_position = if has_genre { 4 } else { 3 };
    let rating = selected(filters, rating_position).and_then(|state| option_value(&RATINGS, state));
    if let Some(rating) = rating.filter(|value| !value.is_empty()) {
        pairs.push(("minRating", rating.to_owned()));
    }
    pairs
}

fn to_title_case(value: &str) -> String {
    value
        .split(' ')
        .map(|part| {
            let mut characters = part.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        Some("hiatus") => ON_HIATUS,
        Some("dropped") => DROPPED,
        _ => 0,
    }
}

fn format_rating(rating: f64) -> String {
    let formatted = format!("{rating:.1}");
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

fn number_text(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for Nuviatoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_genres();
        let mut filters = build_filters(cached.as_deref().unwrap_or_default());
        if cached.is_none() {
            let _preload = self.load_genres().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        Ok(filters)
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
            && let PrefValue::Bool(value) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            prefs.hide_locked_chapters = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_comics(page, None, "popular", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_comics(page, None, "newest", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.cached_genres().unwrap_or_default();
        let mut sort = "popular";
        let pairs = search_pairs(filters, &genres, &mut sort);
        self.fetch_comics(page, Some(query), sort, &pairs).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(&format!("{BASE_URL}/api/comics/{}", manga.url))
            .await?;
        let detail: DetailResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let hide_locked = self.hide_locked_chapters();
        Ok(MangaUpdate {
            chapters: detail.data.to_schapters(hide_locked),
            manga: detail.data.to_smanga(true),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/comics/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/comics/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(id) = chapter
            .memo
            .get("chapterId")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(Vec::new());
        };
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/comic-chapters/{id}/content"
            )))
            .await?;
        if !(200..300).contains(&response.code) {
            if response.code == 402 {
                return Err(SourceError::Other(
                    "Log in via WebView and unlock this chapter with coins to read.".to_owned(),
                ));
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let dto: ContentResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pages = dto.data.pages;
        pages.sort_by_key(|page| page.index);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url),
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
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_case_keeps_the_rest_of_the_word() {
        assert_eq!(to_title_case("manhwa"), "Manhwa");
        assert_eq!(to_title_case("slice of life"), "Slice Of Life");
        assert_eq!(to_title_case(""), "");
    }

    #[test]
    fn rating_drops_a_trailing_zero() {
        assert_eq!(format_rating(5.0), "5");
        assert_eq!(format_rating(4.5), "4.5");
        assert_eq!(format_rating(4.94), "4.9");
        assert_eq!(format_rating(4.96), "5");
    }

    #[test]
    fn chapter_numbers_use_the_kotlin_short_form() {
        assert_eq!(number_text(37.0), "37");
        assert_eq!(number_text(30.5), "30.5");
        assert_eq!(number_text(-1.0), "-1");
    }

    #[test]
    fn statuses_match_the_smanga_constants() {
        assert_eq!(parse_status(Some("ONGOING")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(Some("hiatus")), 6);
        assert_eq!(parse_status(Some("dropped")), 7);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn search_urls_keep_the_requested_order() {
        let url = Nuviatoon::comics_url(
            2,
            Some("love"),
            "rating",
            &[("status", "ONGOING".to_owned())],
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "https://nuviatoon.org/api/comics?page=2&pageSize=18&q=love&status=ONGOING&sort=rating"
        );
    }

    #[test]
    fn sort_and_filters_come_from_their_positions() {
        let genres = vec![("Romance".to_owned(), "romance".to_owned())];
        let filters = vec![
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                select_state: Some(2),
                ..FilterChange::default()
            },
        ];
        let mut sort = "popular";
        let pairs = search_pairs(&filters, &genres, &mut sort);
        assert_eq!(sort, "rating");
        assert_eq!(
            pairs,
            vec![
                ("genre", "romance".to_owned()),
                ("type", "MANHWA".to_owned()),
            ]
        );
    }

    #[test]
    fn instants_parse_to_milliseconds() {
        assert_eq!(parse_instant("2026-12-06T21:28:34.749Z"), 1_796_592_514_749);
        assert_eq!(parse_instant("not a date"), 0);
    }
}
