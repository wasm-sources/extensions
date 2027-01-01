#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Ordering;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone};
use chrono_tz::America::Santiago;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lecturacelestialmoon.site";
const SOURCE_ID: i64 = 7_771_256_386_177_960_897;
const MISSING_SERIES: &str = "Series not found on the site, migrate this entry";
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const OTHER_HOSTS: [&str; 2] = [
    "palegoldenrod-mallard-636284.hostingersite.com",
    "mediumaquamarine-cheetah-476183.hostingersite.com",
];

const STATUSES: [&str; 4] = ["Todos", "En emisión", "Finalizada", "En pausa"];
const SORTS: [&str; 5] = [
    "Más leídas (semana)",
    "Actualizaciones",
    "Título A-Z",
    "Más leídas (hoy)",
    "Más leídas (total)",
];

#[derive(Deserialize)]
struct Catalog {
    state: State,
}

#[derive(Deserialize)]
struct State {
    books: Vec<Book>,
    chapters: Vec<Upload>,
}

impl State {
    fn published_books(&self) -> impl Iterator<Item = &Book> {
        self.books
            .iter()
            .filter(|book| book.visibility == "Publicada")
    }

    fn genres(&self) -> Vec<String> {
        let mut genres: Vec<String> = self
            .published_books()
            .flat_map(|book| book.genres.iter().cloned())
            .collect();
        genres.sort();
        genres.dedup();
        genres
    }

    fn chapters_of(&self, book: &Book) -> Vec<SChapter> {
        let imported = book
            .imported_chapters
            .iter()
            .filter(|chapter| chapter.status == "Publicado")
            .map(|chapter| chapter.to_chapter(&book.id));
        let uploaded = self
            .chapters
            .iter()
            .filter(|chapter| chapter.book == book.id && chapter.status == "Publicado")
            .map(|chapter| chapter.to_chapter(&book.id));
        let mut chapters: Vec<SChapter> = imported.chain(uploaded).collect();
        chapters.sort_by(|a, b| {
            b.chapter_number
                .partial_cmp(&a.chapter_number)
                .unwrap_or(Ordering::Equal)
        });
        chapters
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Book {
    id: String,
    title: String,
    author: String,
    genres: Vec<String>,
    status: String,
    visibility: String,
    adult: bool,
    rating: f64,
    #[serde(default)]
    rating_count: i64,
    views: i64,
    #[serde(default)]
    period_views: Option<PeriodViews>,
    cover: String,
    synopsis: String,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    imported_chapters: Vec<ImportedChapter>,
}

#[derive(Deserialize)]
struct PeriodViews {
    day: i64,
    week: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportedChapter {
    number: f64,
    label: String,
    title: String,
    date: String,
    status: String,
}

impl ImportedChapter {
    fn to_chapter(&self, book_id: &str) -> SChapter {
        let label = if self.label.starts_with(|c: char| c.is_ascii_digit()) {
            format!("Capítulo {}", strip_leading_zeros(&self.label))
        } else {
            self.label.clone()
        };
        let name = if is_blank(&self.title) || contains_ignore_case(&label, &self.title) {
            label
        } else {
            format!("{label} - {}", self.title)
        };
        SChapter {
            url: chapter_path(book_id, self.number),
            name,
            chapter_number: short_float(self.number),
            date_upload: parse_local_date(&self.date).unwrap_or(0),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct Upload {
    book: String,
    number: f64,
    title: String,
    status: String,
    #[serde(default)]
    date: Option<String>,
}

impl Upload {
    fn to_chapter(&self, book_id: &str) -> SChapter {
        let name = format!("Capítulo {}", number_text(self.number));
        let name = if is_blank(&self.title) {
            name
        } else {
            format!("{name} - {}", self.title)
        };
        SChapter {
            url: chapter_path(book_id, self.number),
            name,
            chapter_number: short_float(self.number),
            date_upload: self.date.as_deref().and_then(parse_instant).unwrap_or(0),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct Reader {
    chapter: ReaderChapter,
}

#[derive(Deserialize)]
struct ReaderChapter {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    src: String,
}

impl Book {
    fn to_smanga(&self, base: &Url) -> SManga {
        let thumbnail_url = if is_blank(&self.cover) {
            None
        } else {
            base.join(&self.cover).ok().map(|url| url.to_string())
        };
        let mut genres = self.genres.clone();
        if self.adult {
            genres.push("+18".to_owned());
        }
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            artist: None,
            author: Some(self.author.clone()).filter(|author| !is_blank(author)),
            description: self.description(),
            genre: Some(genres.join(", ")).filter(|genre| !genre.is_empty()),
            status: match self.status.as_str() {
                "En emisión" => 1,
                "Finalizada" => 2,
                "En pausa" => 6,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            thumbnail_url,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn description(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.rating_count > 0 {
            parts.push(format!(
                "★ {}/10 · {} valoraciones",
                number_text(self.rating),
                self.rating_count
            ));
        }
        let synopsis = collapse_blank_lines(&self.synopsis.replace('\r', ""));
        let synopsis = synopsis.trim();
        if !synopsis.is_empty() {
            parts.push(synopsis.to_owned());
        }
        Some(parts.join("\n\n")).filter(|description| !description.is_empty())
    }

    fn latest_chapter(&self, state: &State) -> i64 {
        state
            .chapters_of(self)
            .iter()
            .map(|chapter| chapter.date_upload)
            .max()
            .unwrap_or(0)
    }
}

pub struct CelestialMoon {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
}

impl CelestialMoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Celestial Moon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Celestial Moon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn base_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<String>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn fetch_catalog(&self) -> Result<State, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/index.php?action=public"
            )))
            .await?
            .success()?;
        let catalog: Catalog = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let state = catalog.state;
        self.store_genres(state.genres());
        Ok(state)
    }

    fn selected(filters: &[FilterChange], position: i32) -> Option<usize> {
        filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
    }

    async fn search_page(
        &self,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = Self::base_url()?;
        let state = self.fetch_catalog().await?;
        let genres = self.cached_genres().unwrap_or_default();
        let (status_position, sort_position) = if genres.is_empty() { (0, 2) } else { (1, 3) };
        let genre = Self::selected(filters, 0)
            .filter(|_| !genres.is_empty())
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| genres.get(index).cloned());
        let status = Self::selected(filters, status_position)
            .and_then(|state| STATUSES.get(state).copied())
            .filter(|status| *status != STATUSES[0])
            .map(str::to_owned);
        let sort = Self::selected(filters, sort_position).unwrap_or(0);
        let keyword = query.trim().to_lowercase();

        let mut books: Vec<&Book> = state
            .published_books()
            .filter(|book| {
                let mut haystack = book.title.clone();
                for genre in &book.genres {
                    haystack.push(' ');
                    haystack.push_str(genre);
                }
                (keyword.is_empty() || haystack.to_lowercase().contains(&keyword))
                    && genre
                        .as_deref()
                        .is_none_or(|genre| book.genres.iter().any(|item| item == genre))
                    && status.as_deref().is_none_or(|status| book.status == status)
            })
            .collect();

        sort_books(&mut books, &state, sort);
        let mangas = books.iter().map(|book| book.to_smanga(&base)).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Self::base_url()?;
        let known_host = url.host_str() == base.host_str()
            || url
                .host_str()
                .is_some_and(|host| OTHER_HOSTS.contains(&host));
        let segments = path_segments(url);
        if !known_host || segments.len() < 2 {
            return Ok(None);
        }
        if !matches!(
            *segments.first().ok_or(SourceError::NotFound)?,
            "obra" | "leer"
        ) {
            return Ok(None);
        }
        let id = *segments.get(1).ok_or(SourceError::NotFound)?;
        let state = self.fetch_catalog().await?;
        Ok(state
            .published_books()
            .find(|book| book.id == id)
            .map(|book| book.to_smanga(&base)))
    }

    fn book_id(manga: &SManga) -> Option<String> {
        if manga.url.starts_with('/') {
            manga
                .memo
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            Some(manga.url.clone())
        }
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let base = Self::base_url()?;
        let state = self.fetch_catalog().await?;
        let book = if let Some(id) = Self::book_id(manga) {
            state.published_books().find(|book| book.id == id)
        } else {
            let slug = base
                .join(&manga.url)
                .ok()
                .and_then(|url| path_segments(&url).last().copied().map(str::to_owned))
                .unwrap_or_default();
            state.published_books().find(|book| {
                book.source_url
                    .as_deref()
                    .and_then(|url| Url::parse(url).ok())
                    .and_then(|url| path_segments(&url).last().copied().map(str::to_owned))
                    .is_some_and(|last| last == slug)
            })
        }
        .ok_or_else(|| SourceError::Other(MISSING_SERIES.to_owned()))?;
        let mut details = book.to_smanga(&base);
        details.url.clone_from(&manga.url);
        details
            .memo
            .insert("id".to_owned(), Value::from(book.id.clone()));
        Ok(MangaUpdate {
            manga: details,
            chapters: state.chapters_of(book),
            related: None,
        })
    }
}

fn path_segments(url: &Url) -> Vec<&str> {
    url.path_segments()
        .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect())
}

fn sort_books(books: &mut [&Book], state: &State, sort: usize) {
    match sort {
        1 => books.sort_by_key(|book| std::cmp::Reverse(book.latest_chapter(state))),
        2 => books.sort_by_key(|book| book.title.clone()),
        3 => books.sort_by_key(|book| std::cmp::Reverse(book.day_views())),
        4 => books.sort_by_key(|book| std::cmp::Reverse(book.views)),
        _ => books.sort_by_key(|book| std::cmp::Reverse(book.week_views())),
    }
}

impl Book {
    fn day_views(&self) -> i64 {
        self.period_views.as_ref().map_or(0, |views| views.day)
    }

    fn week_views(&self) -> i64 {
        self.period_views.as_ref().map_or(0, |views| views.week)
    }
}

fn build_filters(genres: Option<&[String]>) -> Vec<Filter> {
    let mut filters = Vec::new();
    if let Some(genres) = genres {
        filters.push(Filter::Select {
            name: "Género".to_owned(),
            values: std::iter::once("Todos".to_owned())
                .chain(genres.iter().cloned())
                .collect(),
            default: 0,
        });
    }
    filters.push(Filter::Select {
        name: "Estado".to_owned(),
        values: STATUSES.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    });
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.push(Filter::Select {
        name: "Ordenar por".to_owned(),
        values: SORTS.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    });
    filters
}

fn collapse_blank_lines(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut newlines = 0;
    for character in text.chars() {
        if character == '\n' {
            newlines += 1;
            if newlines > 2 {
                continue;
            }
        } else {
            newlines = 0;
        }
        collapsed.push(character);
    }
    collapsed
}

fn strip_leading_zeros(label: &str) -> String {
    let digits_end = label
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(label.len());
    let digits = &label[..digits_end];
    let rest = &label[digits_end..];
    let stripped = digits.trim_start_matches('0');
    match stripped {
        "" if !digits.is_empty() => format!("0{rest}"),
        _ => format!("{stripped}{rest}"),
    }
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn number_text(number: f64) -> String {
    let text = format!("{number}");
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32"
)]
fn short_float(number: f64) -> f32 {
    number as f32
}

fn chapter_path(book_id: &str, number: f64) -> String {
    format!("/leer/{book_id}/{}", number_text(number))
}

fn parse_local_date(date: &str) -> Option<i64> {
    let naive = NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S").ok()?;
    Santiago
        .from_local_datetime(&naive)
        .earliest()
        .map(|date| date.timestamp_millis())
}

fn parse_instant(date: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(date)
        .ok()
        .map(|date| date.timestamp_millis())
}

#[async_trait]
impl Source for CelestialMoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_genres();
        let mut filters = build_filters(cached.as_deref());
        if cached.is_none() {
            let _preload = self.fetch_catalog().await;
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
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let sort = FilterChange {
            position: 3,
            select_state: Some(0),
            ..FilterChange::default()
        };
        self.search_page("", &[sort]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let sort = FilterChange {
            position: 3,
            select_state: Some(1),
            ..FilterChange::default()
        };
        self.search_page("", &[sort]).await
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
        self.search_page(query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            Self::book_id(manga)
                .map_or_else(|| BASE_URL.to_owned(), |id| format!("{BASE_URL}/obra/{id}"))
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = Self::base_url()?;
        let url = base
            .join(&chapter.url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let segments = path_segments(&url);
        if segments.len() != 3 || *segments.first().ok_or(SourceError::NotFound)? != "leer" {
            return Err(SourceError::Other("Refresh the chapter list".to_owned()));
        }
        let api = format!(
            "{BASE_URL}/api/index.php?action=chapter&book={}&number={}",
            *segments.get(1).ok_or(SourceError::NotFound)?,
            *segments.get(2).ok_or(SourceError::NotFound)?
        );
        let response = self.net.send(Request::get(api)).await?.success()?;
        let reader: Reader = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(reader
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.src.clone()),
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

    fn book(title: &str, views: i64, week: i64) -> Book {
        Book {
            id: title.to_owned(),
            title: title.to_owned(),
            author: String::new(),
            genres: Vec::new(),
            status: String::new(),
            visibility: "Publicada".to_owned(),
            adult: false,
            rating: 0.0,
            rating_count: 0,
            views,
            period_views: Some(PeriodViews { day: 0, week }),
            cover: String::new(),
            synopsis: String::new(),
            source_url: None,
            imported_chapters: Vec::new(),
        }
    }

    #[test]
    fn numbers_lose_a_trailing_zero_fraction() {
        assert_eq!(number_text(96.0), "96");
        assert_eq!(number_text(96.01), "96.01");
        assert_eq!(number_text(10.0), "10");
        assert_eq!(number_text(9.5), "9.5");
    }

    #[test]
    fn chapter_paths_use_the_short_number() {
        assert_eq!(chapter_path("wp-23027", 96.0), "/leer/wp-23027/96");
        assert_eq!(chapter_path("wp-23027", 96.01), "/leer/wp-23027/96.01");
    }

    #[test]
    fn leading_zeros_are_stripped_but_a_digit_stays() {
        assert_eq!(strip_leading_zeros("02"), "2");
        assert_eq!(strip_leading_zeros("0010"), "10");
        assert_eq!(strip_leading_zeros("0"), "0");
        assert_eq!(strip_leading_zeros("007 - extra"), "7 - extra");
    }

    #[test]
    fn blank_lines_collapse_to_one_empty_line() {
        assert_eq!(collapse_blank_lines("a\n\n\n\nb"), "a\n\nb");
        assert_eq!(collapse_blank_lines("a\nb"), "a\nb");
    }

    #[test]
    fn local_dates_use_the_santiago_zone() {
        assert_eq!(
            parse_local_date("2025-05-04 03:08:59"),
            Some(1_746_342_539_000)
        );
        assert_eq!(parse_local_date("nope"), None);
    }

    #[test]
    fn instants_are_parsed_from_iso_text() {
        assert_eq!(
            parse_instant("2026-10-27T23:25:47Z"),
            Some(1_793_143_547_000)
        );
        assert_eq!(parse_instant("2026-10-27 23:25:47"), None);
    }

    #[test]
    fn sorts_are_stable_and_descending() {
        let state = State {
            books: Vec::new(),
            chapters: Vec::new(),
        };
        let first = book("a", 1, 5);
        let second = book("b", 1, 5);
        let third = book("c", 3, 1);
        let mut books = vec![&first, &second, &third];
        sort_books(&mut books, &state, 0);
        let titles: Vec<&str> = books.iter().map(|book| book.title.as_str()).collect();
        assert_eq!(titles, ["a", "b", "c"]);
        sort_books(&mut books, &state, 4);
        let titles: Vec<&str> = books.iter().map(|book| book.title.as_str()).collect();
        assert_eq!(titles, ["c", "a", "b"]);
    }

    #[test]
    fn descriptions_join_the_rating_and_the_synopsis() {
        let mut book = book("a", 0, 0);
        book.rating = 10.0;
        book.rating_count = 2;
        book.synopsis = " hi\r\n\n\n\nthere ".to_owned();
        assert_eq!(
            book.description().unwrap_or_default(),
            "★ 10/10 · 2 valoraciones\n\nhi\n\nthere"
        );
        book.rating_count = 0;
        book.synopsis = String::new();
        assert_eq!(book.description(), None);
    }
}
