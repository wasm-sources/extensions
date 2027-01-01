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
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.schalescans.com";
const SOURCE_ID: i64 = 135_437_514_280_789_093;
const API_URL: &str = "https://xqjjktixlttbqbsdpaxe.supabase.co/rest/v1";
const API_KEY: &str = "sb_publishable__ow-g4H00jio3RK5qQaJuA_87iakWRc";
const DOMAIN: &str = "schalescans.com";
const PREF_SHOW_NSFW: &str = "pref_show_nsfw";
const MEMO_R18: &str = "r18";
const MEMO_SLUG: &str = "slug";
const MEMO_NUMBER: &str = "number";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const BROWSE_SELECT: &str =
    "id,title,slug,cover_url,is_r18,created_at,chapters(published_at,created_at)";

const SITES: &[(&str, &str)] = &[("All", ""), ("Main site", "false"), ("R18 site", "true")];
const RATING_LABELS: [&str; 4] = ["Safe", "Suggestive", "Erotica", "Pornographic"];
const RATING_VALUES: [&str; 4] = ["safe", "suggestive", "erotica", "pornographic"];
const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Oneshot", "Oneshot"),
    ("Hiatus", "Hiatus"),
    ("Dropped", "Dropped"),
];
const SORTS: &[(&str, &str)] = &[
    ("Latest release", ""),
    ("Recently added", "created_at.desc"),
    ("A to Z", "title.asc"),
];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

#[derive(Deserialize)]
struct SeriesDto {
    id: String,
    title: String,
    slug: String,
    cover_url: Option<String>,
    is_r18: bool,
    created_at: String,
    chapters: Vec<LatestChapterDto>,
}

#[derive(Deserialize)]
struct LatestChapterDto {
    published_at: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
struct SeriesDetailsDto {
    id: String,
    title: String,
    slug: String,
    cover_url: Option<String>,
    description: Option<String>,
    status: Option<String>,
    is_r18: bool,
    alt_titles: Option<Vec<String>>,
    authors: Option<Vec<AuthorDto>>,
    series_genres: Vec<SeriesGenreDto>,
    chapters: Vec<ChapterDto>,
    mangadex_id: Option<String>,
    anilist_id: Option<i64>,
    mal_id: Option<i64>,
    store_links: Option<Vec<LinkDto>>,
    read_elsewhere: Option<Vec<ReadElsewhereDto>>,
}

#[derive(Deserialize)]
struct AuthorDto {
    name: String,
    role: String,
}

#[derive(Deserialize)]
struct LinkDto {
    label: String,
    url: String,
}

#[derive(Deserialize)]
struct ReadElsewhereDto {
    label: String,
    url: String,
    from: Option<f64>,
    to: Option<f64>,
}

#[derive(Deserialize)]
struct SeriesGenreDto {
    genres: GenreDto,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    chapter_number: f64,
    volume_number: Option<f64>,
    title: Option<String>,
    published_at: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
struct ChapterPagesDto {
    series: SeriesFlagDto,
    chapter_pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct SeriesFlagDto {
    is_r18: bool,
}

#[derive(Deserialize)]
struct PageDto {
    object_key: String,
}

pub struct Schalescans {
    info: SourceInfo,
    net: Net,
    show_nsfw: Mutex<bool>,
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn timestamp(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn number_text(value: f64) -> String {
    value.to_string()
}

fn to_title_case(value: &str) -> String {
    value
        .split(' ')
        .map(|word| {
            let mut characters = word.chars();
            match characters.next() {
                Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed" | "oneshot") => 2,
        Some("hiatus") => 6,
        Some("dropped") => 7,
        _ => 0,
    }
}

fn genre_names(genres: &[SeriesGenreDto], title_case: bool) -> Vec<String> {
    genres
        .iter()
        .map(|genre| {
            if title_case {
                to_title_case(&genre.genres.name)
            } else {
                genre.genres.name.clone()
            }
        })
        .collect()
}

impl SeriesDetailsDto {
    fn external_links(&self) -> Vec<ext_common::api::ExternalLink> {
        let mut links = Vec::new();
        let mut push = |label: String, url: String| {
            links.push(ext_common::api::ExternalLink {
                label,
                url,
                language: None,
            });
        };
        if let Some(id) = &self.mangadex_id {
            push(
                "MangaDex".to_owned(),
                format!("https://mangadex.org/title/{id}"),
            );
        }
        if let Some(id) = self.anilist_id {
            push(
                "AniList".to_owned(),
                format!("https://anilist.co/manga/{id}"),
            );
        }
        if let Some(id) = self.mal_id {
            push(
                "MyAnimeList".to_owned(),
                format!("https://myanimelist.net/manga/{id}"),
            );
        }
        for link in self.store_links.iter().flatten() {
            push(link.label.clone(), link.url.clone());
        }
        for link in self.read_elsewhere.iter().flatten() {
            let mut label = link.label.clone();
            if let (Some(from), Some(to)) = (link.from, link.to) {
                label = format!("{label} (Ch. {}–{})", number_text(from), number_text(to));
            }
            push(label, link.url.clone());
        }
        links
    }
    fn links(&self) -> Vec<String> {
        let mut links = Vec::new();
        if let Some(id) = &self.mangadex_id {
            links.push(format!("[MangaDex](https://mangadex.org/title/{id})"));
        }
        if let Some(id) = self.anilist_id {
            links.push(format!("[AniList](https://anilist.co/manga/{id})"));
        }
        if let Some(id) = self.mal_id {
            links.push(format!("[MyAnimeList](https://myanimelist.net/manga/{id})"));
        }
        for link in self.store_links.iter().flatten() {
            links.push(format!("[{}]({})", link.label, link.url));
        }
        for elsewhere in self.read_elsewhere.iter().flatten() {
            links.push(elsewhere.render());
        }
        links
    }

    fn to_smanga(&self) -> SManga {
        let authors: Vec<&AuthorDto> = self
            .authors
            .iter()
            .flatten()
            .filter(|author| author.role == "author")
            .collect();
        let artists: Vec<&AuthorDto> = self
            .authors
            .iter()
            .flatten()
            .filter(|author| author.role == "artist")
            .collect();
        let author = join_names(&authors);
        let artist = join_names(&artists);
        let mut description = self
            .description
            .as_ref()
            .map_or_else(String::new, |description| description.trim().to_owned());
        if let Some(alt_titles) = self.alt_titles.as_ref().filter(|titles| !titles.is_empty()) {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternative titles:\n");
            description.push_str(
                &alt_titles
                    .iter()
                    .map(|title| format!("- {title}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        let links = self.links();
        if !links.is_empty() {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Links:\n");
            description.push_str(
                &links
                    .iter()
                    .map(|link| format!("- {link}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            author,
            artist,
            genres: genre_names(&self.series_genres, true),
            alt_titles: self.alt_titles.clone().unwrap_or_default(),
            external_links: self.external_links(),
            trackers: [
                (ext_common::api::MangaTracker::AniList, self.anilist_id),
                (ext_common::api::MangaTracker::MyAnimeList, self.mal_id),
            ]
            .into_iter()
            .filter_map(|(key, id)| id.map(|id| (key, id.to_string())))
            .collect(),
            genre: Some(genre_names(&self.series_genres, true).join(", ")),
            status: status_code(self.status.as_deref()),
            description: Some(description),
            memo: memo(&self.slug, self.is_r18, None),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn chapters(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug, self.is_r18))
            .collect()
    }
}

impl ReadElsewhereDto {
    fn render(&self) -> String {
        let mut text = format!("[{}]({})", self.label, self.url);
        if let (Some(from), Some(to)) = (self.from, self.to) {
            text.push_str(" (Ch. ");
            text.push_str(&number_text(from));
            text.push('–');
            text.push_str(&number_text(to));
            text.push(')');
        }
        text
    }
}

impl ChapterDto {
    fn to_schapter(&self, series_slug: &str, is_r18: bool) -> SChapter {
        let number = number_text(self.chapter_number);
        let mut name = String::new();
        if let Some(volume) = self.volume_number {
            name.push_str("Vol. ");
            name.push_str(&number_text(volume));
            name.push(' ');
        }
        name.push_str("Ch. ");
        name.push_str(&number);
        if let Some(title) = &self.title {
            name.push_str(": ");
            name.push_str(title);
        }
        SChapter {
            url: self.id.clone(),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number,
            )),
            chapter_number: self.chapter_number.to_string().parse().unwrap_or(-1.0),
            date_upload: self
                .published_at
                .as_deref()
                .map_or_else(|| timestamp(&self.created_at), timestamp),
            volume: self.volume_number.map(|v| v.trunc().to_string()),
            scanlator: None,
            memo: memo(series_slug, is_r18, Some(&number)),
            ..Default::default()
        }
    }
}

fn join_names(authors: &[&AuthorDto]) -> Option<String> {
    let joined = authors
        .iter()
        .map(|author| author.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn memo(slug: &str, r18: bool, number: Option<&str>) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert(MEMO_SLUG.to_owned(), Value::String(slug.to_owned()));
    if let Some(number) = number {
        memo.insert(MEMO_NUMBER.to_owned(), Value::String(number.to_owned()));
    }
    memo.insert(MEMO_R18.to_owned(), Value::Bool(r18));
    memo
}

fn memo_bool(memo: &Map<String, Value>, key: &str) -> Result<bool, SourceError> {
    memo.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| error(&format!("missing memo {key}")))
}

fn memo_text(memo: &Map<String, Value>, key: &str) -> Result<String, SourceError> {
    memo.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| error(&format!("missing memo {key}")))
}

impl SeriesDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            memo: memo(&self.slug, self.is_r18, None),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn latest_at(&self) -> i64 {
        self.chapters.first().map_or_else(
            || timestamp(&self.created_at),
            |chapter| {
                chapter
                    .published_at
                    .as_deref()
                    .map_or_else(|| timestamp(&chapter.created_at), timestamp)
            },
        )
    }
}

#[derive(Default)]
struct SearchState {
    site: usize,
    ratings: [bool; 4],
    status: usize,
    sort: usize,
}

impl SearchState {
    fn from_changes(show_nsfw: bool) -> Self {
        Self {
            site: 0,
            ratings: [true, true, show_nsfw, show_nsfw],
            status: 0,
            sort: 0,
        }
    }

    fn apply(&mut self, changes: &[FilterChange]) {
        for change in changes {
            match change.position {
                0 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                    {
                        self.site = state;
                    }
                }
                1 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Some(checked) = inner.check_box_state
                        && let Ok(index) = usize::try_from(inner.position)
                        && let Some(slot) = self.ratings.get_mut(index)
                    {
                        *slot = checked;
                    }
                }
                2 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                    {
                        self.status = state;
                    }
                }
                3 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                    {
                        self.sort = state;
                    }
                }
                _ => {}
            }
        }
    }

    fn site(&self) -> Option<&'static str> {
        SITES
            .get(self.site)
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty())
    }

    fn rating(&self) -> Option<String> {
        let checked = self.ratings.iter().filter(|checked| **checked).count();
        (checked < self.ratings.len()).then(|| {
            RATING_VALUES
                .iter()
                .zip(self.ratings)
                .filter(|(_, checked)| *checked)
                .map(|(value, _)| (*value).to_owned())
                .collect::<Vec<_>>()
                .join(",")
        })
    }

    fn status(&self) -> Option<&'static str> {
        STATUSES
            .get(self.status)
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty())
    }

    fn sort(&self) -> Option<&'static str> {
        SORTS
            .get(self.sort)
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty())
    }
}

impl Schalescans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Schale Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Schale Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_nsfw: Mutex::new(true),
        }
    }

    fn show_nsfw(&self) -> bool {
        match self.show_nsfw.lock() {
            Ok(value) => *value,
            Err(_) => true,
        }
    }

    fn api_headers(request: Request) -> Request {
        request.header("apikey", API_KEY)
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Self::api_headers(Request::get(url)))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("api: {error}")))
    }

    fn api_url(path: &str, params: &[(&str, String)]) -> String {
        let mut url = format!("{API_URL}/{path}?");
        let mut first = true;
        for (key, value) in params {
            if !first {
                url.push('&');
            }
            first = false;
            url.push_str(&encode_query(key));
            url.push('=');
            url.push_str(&encode_query(value));
        }
        url
    }

    fn site_url(is_r18: bool) -> String {
        if is_r18 {
            format!("https://r18.{DOMAIN}")
        } else {
            BASE_URL.to_owned()
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_NSFW.to_owned()),
            title: Some("Show 18+ content".to_owned()),
            summary: Some(
                "Include R18 site series and erotica/pornographic rated series by default. Can still be changed per search with the Site and Content rating filters."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_nsfw()),
            default: true,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = url.host_str().unwrap_or_default();
        let domain = DOMAIN;
        if host != domain && !host.ends_with(&format!(".{domain}")) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if !matches!(segments.first(), Some(&"manga" | &"read")) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let api_url = Self::api_url(
            "series",
            &[
                ("select", BROWSE_SELECT.to_owned()),
                ("slug", format!("eq.{slug}")),
                ("chapters.limit", "1".to_owned()),
            ],
        );
        let series: Vec<SeriesDto> = self.read(&api_url).await?;
        Ok(series.first().map(SeriesDto::to_smanga))
    }
}

#[async_trait]
impl Source for Schalescans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let show_nsfw = self.show_nsfw();
        let mut filters = vec![
            Filter::Select {
                name: "Site".to_owned(),
                values: SITES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: i32::from(!show_nsfw),
            },
            Filter::Group {
                name: "Content rating".to_owned(),
                filters: RATING_LABELS
                    .iter()
                    .enumerate()
                    .map(|(index, label)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: index < 2 || show_nsfw,
                    })
                    .collect(),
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
        filters.push(Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        });
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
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
            && let PrefValue::Bool(show) = value
            && let Ok(mut guard) = self.show_nsfw.lock()
        {
            *guard = show;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(self.show_nsfw());
        let mut params: Vec<(&str, String)> = vec![
            ("select", BROWSE_SELECT.to_owned()),
            ("chapters.pages_ready", "eq.true".to_owned()),
            ("chapters.order", "published_at.desc.nullslast".to_owned()),
            ("chapters.limit", "1".to_owned()),
        ];
        if let Some(site) = state.site() {
            params.push(("is_r18", format!("eq.{site}")));
        }
        if let Some(status) = state.status() {
            params.push(("status", format!("eq.{status}")));
        }
        let api_url = Self::api_url("series", &params);
        let series: Vec<SeriesDto> = self.read(&api_url).await?;
        let mut sorted = series;
        sorted.sort_by_key(|series| std::cmp::Reverse(series.latest_at()));
        Ok(Self::collect(&sorted))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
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
        let mut state = SearchState::from_changes(self.show_nsfw());
        state.apply(filters);
        let mut params: Vec<(&str, String)> = vec![
            ("select", BROWSE_SELECT.to_owned()),
            ("chapters.pages_ready", "eq.true".to_owned()),
            ("chapters.order", "published_at.desc.nullslast".to_owned()),
            ("chapters.limit", "1".to_owned()),
        ];
        if !query.trim().is_empty() {
            params.push(("title", format!("ilike.*{}*", query.trim())));
        }
        if let Some(site) = state.site() {
            params.push(("is_r18", format!("eq.{site}")));
        }
        if let Some(rating) = state.rating() {
            params.push(("content_rating", format!("in.({rating})")));
        }
        if let Some(status) = state.status() {
            params.push(("status", format!("eq.{status}")));
        }
        if let Some(sort) = state.sort() {
            params.push(("order", sort.to_owned()));
        }
        let api_url = Self::api_url("series", &params);
        let series: Vec<SeriesDto> = self.read(&api_url).await?;
        if state.sort().is_none() {
            let mut sorted = series;
            sorted.sort_by_key(|series| std::cmp::Reverse(series.latest_at()));
            Ok(Self::collect(&sorted))
        } else {
            Ok(Self::collect(&series))
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let api_url = Self::api_url(
            "series",
            &[
                (
                    "select",
                    "id,title,slug,cover_url,description,status,is_r18,alt_titles,authors,mangadex_id,anilist_id,mal_id,store_links,read_elsewhere,series_genres(genres(name)),chapters(id,chapter_number,volume_number,title,published_at,created_at)"
                        .to_owned(),
                ),
                ("id", format!("eq.{}", manga.url)),
                ("chapters.pages_ready", "eq.true".to_owned()),
                ("chapters.order", "chapter_number.desc".to_owned()),
            ],
        );
        let series: Vec<SeriesDetailsDto> = self.read(&api_url).await?;
        let series = series
            .into_iter()
            .next()
            .ok_or_else(|| error("series not found"))?;
        let mut details = series.to_smanga();
        details.url.clone_from(&manga.url);
        details.memo = manga.memo;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: series.chapters(),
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
                "{}/manga/{}",
                Self::site_url(memo_bool(&manga.memo, MEMO_R18)?),
                memo_text(&manga.memo, MEMO_SLUG)?
            )),
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(format!(
                "{}/read/{}/{}",
                Self::site_url(memo_bool(&chapter.memo, MEMO_R18)?),
                memo_text(&chapter.memo, MEMO_SLUG)?,
                memo_text(&chapter.memo, MEMO_NUMBER)?
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let api_url = Self::api_url(
            "chapters",
            &[
                (
                    "select",
                    "series(is_r18),chapter_pages(object_key)".to_owned(),
                ),
                ("id", format!("eq.{}", chapter.url)),
                ("chapter_pages.order", "page_number.asc".to_owned()),
            ],
        );
        let pages: Vec<ChapterPagesDto> = self.read(&api_url).await?;
        let data = pages
            .into_iter()
            .next()
            .ok_or_else(|| error("chapter not found"))?;
        let image_host = if data.series.is_r18 {
            format!("https://img-r18.{DOMAIN}")
        } else {
            format!("https://img.{DOMAIN}")
        };
        Ok(data
            .chapter_pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{image_host}/{}", page.object_key)),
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

impl Schalescans {
    fn collect(series: &[SeriesDto]) -> MangasPage {
        MangasPage {
            mangas: series
                .iter()
                .filter(|series| !series.chapters.is_empty())
                .map(SeriesDto::to_smanga)
                .collect(),
            has_next_page: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_timestamps_into_millis() {
        assert_eq!(
            timestamp("2026-12-05T20:32:02.082+00:00"),
            1_796_502_722_082
        );
        assert_eq!(timestamp("nope"), 0);
    }

    #[test]
    fn formats_chapter_numbers_without_a_trailing_zero() {
        assert_eq!(number_text(11.0), "11");
        assert_eq!(number_text(10.5), "10.5");
        assert_eq!(number_text(1.25), "1.25");
    }

    #[test]
    fn title_cases_lowercase_r18_genres() {
        assert_eq!(to_title_case("isekai"), "Isekai");
        assert_eq!(to_title_case("slice of life"), "Slice Of Life");
    }

    #[test]
    fn maps_api_statuses() {
        assert_eq!(status_code(Some("Ongoing")), 1);
        assert_eq!(status_code(Some("oneshot")), 2);
        assert_eq!(status_code(Some("Hiatus")), 6);
        assert_eq!(status_code(Some("Dropped")), 7);
        assert_eq!(status_code(Some("?")), 0);
    }

    #[test]
    fn selects_ratings_only_when_some_are_unchecked() {
        let mut state = SearchState::from_changes(true);
        assert_eq!(state.rating(), None);
        state.ratings = [true, true, false, false];
        assert_eq!(state.rating().as_deref(), Some("safe,suggestive"));
        state.ratings = [false, false, true, true];
        assert_eq!(state.rating().as_deref(), Some("erotica,pornographic"));
    }

    #[test]
    fn reads_site_status_and_sort_values() {
        let mut state = SearchState::from_changes(true);
        assert_eq!(state.site(), None);
        assert_eq!(state.status(), None);
        assert_eq!(state.sort(), None);
        state.site = 2;
        state.status = 3;
        state.sort = 1;
        assert_eq!(state.site(), Some("true"));
        assert_eq!(state.status(), Some("Oneshot"));
        assert_eq!(state.sort(), Some("created_at.desc"));
    }

    #[test]
    fn builds_api_urls_with_okhttp_encoding() {
        assert_eq!(
            Schalescans::api_url(
                "series",
                &[
                    ("select", BROWSE_SELECT.to_owned()),
                    ("title", "ilike.*love*".to_owned()),
                ]
            ),
            "https://xqjjktixlttbqbsdpaxe.supabase.co/rest/v1/series?select=id%2Ctitle%2Cslug%2Ccover_url%2Cis_r18%2Ccreated_at%2Cchapters%28published_at%2Ccreated_at%29&title=ilike.*love*"
        );
    }

    #[test]
    fn builds_site_urls_from_memo() {
        let source = Schalescans::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let manga = SManga {
            url: "id".to_owned(),
            memo: memo("slug-here", true, None),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "chapter-id".to_owned(),
            memo: memo("slug-here", false, Some("11")),
            ..SChapter::default()
        };
        let (manga_url, chapter_urls) = run_urls(&source, Some(&manga), &[chapter]);
        assert_eq!(
            manga_url.as_deref(),
            Some("https://r18.schalescans.com/manga/slug-here")
        );
        assert_eq!(
            chapter_urls,
            vec![Some(
                "https://www.schalescans.com/read/slug-here/11".to_owned()
            )]
        );
    }

    fn run_urls(
        source: &Schalescans,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> (Option<String>, Vec<Option<String>>) {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(source.urls(manga, chapters))
            .unwrap()
    }
}
