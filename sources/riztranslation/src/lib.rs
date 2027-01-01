#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://riztranslation.pages.dev";
const API_URL: &str = "https://uefnaojxivvxeamljskn.supabase.co/rest/v1";
const API_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InVlZm5hb2p4aXZ2eGVhbWxqc2tuIiwicm9sZSI6ImFub24iLCJpYXQiOjE3NDc3MTU5MjksImV4cCI6MjA2MzI5MTkyOX0._lBN5puTvATwtYodg4zbcoTwg0ss3j2BebD8WoHt9A";
const SOURCE_ID: i64 = 7_209_416_153_926_734_838;
const PAGE_SIZE: i32 = 20;
const LATEST_PAGE_SIZE: i32 = 30;
const JAKARTA_OFFSET_SECONDS: i32 = 7 * 60 * 60;
const NOVELS_FILTER: &str = "not.ilike.*novel*";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const UNKNOWN: i32 = 0;

const QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*')
    .remove(b'(')
    .remove(b')')
    .remove(b'!')
    .remove(b':');

const TYPES: [&str; 3] = ["Semua", "Manga", "Web Manga"];
const STATUSES: [&str; 4] = ["Semua", "Ongoing", "Completed", "Oneshot"];
const SORT_LABELS: [&str; 3] = ["Update Terakhir", "Ditambahkan", "A-Z"];
const GENRE_OPTIONS: [(&str, &str); 15] = [
    ("Action", "10"),
    ("Adventure", "11"),
    ("Comedy", "12"),
    ("Drama", "1"),
    ("Fantasy", "9"),
    ("Isekai", "3"),
    ("Lucid Dream", "13"),
    ("Mysteri", "4"),
    ("Romance", "2"),
    ("School Life", "8"),
    ("Sci-Fi", "14"),
    ("Slice of Life", "6"),
    ("Supernatural", "24"),
    ("Time Travel", "19"),
    ("Tragedy", "5"),
];

const FILTER_HAS_CHAPTER: i32 = 0;
const FILTER_TYPE: i32 = 1;
const FILTER_STATUS: i32 = 2;
const FILTER_SORT: i32 = 3;
const FILTER_GENRE: i32 = 4;

#[derive(Deserialize)]
struct BookDto {
    id: i32,
    judul: String,
    cover: Option<String>,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    synopsis: Option<String>,
    genres: Option<Vec<BookGenreDto>>,
}

impl BookDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.judul.clone()),
            thumbnail_url: self.cover.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn to_smanga_details(&self) -> SManga {
        let genre = self.genres.as_ref().map_or_else(String::new, |genres| {
            genres
                .iter()
                .filter_map(|genre| genre.genre.as_ref().and_then(|genre| genre.nama.clone()))
                .collect::<Vec<_>>()
                .join(", ")
        });
        SManga {
            url: self.id.to_string(),
            title: Some(self.judul.clone()),
            thumbnail_url: self.cover.clone(),
            author: self.author.clone(),
            artist: self.artist.clone(),
            description: self.synopsis.clone(),
            genre: Some(genre),
            status: parse_status(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct LatestChapterDto {
    #[serde(rename = "Book")]
    book: Option<BookDto>,
}

#[derive(Deserialize)]
struct BookGenreDto {
    genre: Option<GenreDto>,
}

#[derive(Deserialize)]
struct GenreDto {
    nama: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: i32,
    book_id: i32,
    chapter: Option<f32>,
    nama: Option<String>,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
    isigambar: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let mut name = String::new();
        if let Some(number) = self.chapter {
            let _formatted = write!(name, "Chapter {}", number_text(number));
        }
        if let Some(chapter_name) = self.nama.as_deref().filter(|name| !name.trim().is_empty()) {
            if !name.is_empty() {
                name.push_str(" - ");
            }
            name.push_str(chapter_name);
        }
        SChapter {
            url: format!("{}/{}", self.book_id, self.id),
            name,
            chapter_number: self.chapter.unwrap_or(-1.0),
            scanlator: None,
            date_upload: parse_local_datetime(self.created_at.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

pub struct Riztranslation {
    info: SourceInfo,
    net: Net,
}

impl Riztranslation {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Riztranslation".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Riztranslation ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("apikey", API_KEY))
            .await?
            .success()
    }

    async fn get_books(&self, url: &str) -> Result<Vec<BookDto>, SourceError> {
        let response = self.get(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
        let mut selects = vec!["id", "judul", "cover"];
        let type_filter = match selected_state(filters, FILTER_TYPE) {
            Some(1) => "eq.Manga".to_owned(),
            Some(2) => "eq.Web Manga".to_owned(),
            _ => NOVELS_FILTER.to_owned(),
        };
        let mut selected_genres: Vec<&str> = Vec::new();
        let has_chapter = group_checked(filters, FILTER_HAS_CHAPTER, 0);
        let status_param = match selected_state(filters, FILTER_STATUS) {
            Some(1) => Some("eq.ongoing"),
            Some(2) => Some("ilike.*complete*"),
            Some(3) => Some("eq.oneshot"),
            _ => None,
        };
        let sort_column = sort_state(filters, FILTER_SORT).map_or_else(
            || "updated_at.desc".to_owned(),
            |(index, ascending)| {
                let direction = if ascending { "asc" } else { "desc" };
                match index {
                    0 => format!("updated_at.{direction}"),
                    1 => format!("created_at.{direction}"),
                    2 => format!("judul.{direction}"),
                    _ => "updated_at.desc".to_owned(),
                }
            },
        );
        for (index, (_, id)) in GENRE_OPTIONS.iter().enumerate() {
            if group_checked(filters, FILTER_GENRE, index) {
                selected_genres.push(id);
            }
        }
        if !selected_genres.is_empty() {
            selects.push("Genre!inner(id)");
        }
        if has_chapter {
            selects.push("Chapter!inner()");
        }

        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(status) = status_param {
            params.push(("status", status.to_owned()));
        }
        if !selected_genres.is_empty() {
            params.push(("Genre.id", format!("in.({})", selected_genres.join(","))));
        }
        if !query.is_empty() {
            params.push(("judul", format!("ilike.*{query}*")));
        }
        params.push(("select", selects.join(",")));
        params.push(("type", type_filter));
        params.push(("order", sort_column));
        params.push(("offset", ((page - 1) * PAGE_SIZE).to_string()));
        params.push(("limit", PAGE_SIZE.to_string()));

        let mut out = format!("{API_URL}/Book");
        for (index, (key, value)) in params.iter().enumerate() {
            out.push(if index == 0 { '?' } else { '&' });
            out.push_str(key);
            out.push('=');
            out.push_str(&encode_query(value));
        }
        out
    }

    async fn fetch_latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * LATEST_PAGE_SIZE;
        let url = format!(
            "{API_URL}/Chapter?select=bookId,Book!inner(id,judul,cover)&Book.type={NOVELS_FILTER}&order=created_at.desc&offset={offset}&limit={LATEST_PAGE_SIZE}"
        );
        let response = self.get(&url).await?;
        let chapters: Vec<LatestChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let has_next_page = chapters.len() == usize::try_from(LATEST_PAGE_SIZE).unwrap_or(0);
        let mut mangas: Vec<SManga> = Vec::new();
        for book in chapters.iter().filter_map(|chapter| chapter.book.as_ref()) {
            if !mangas.iter().any(|manga| manga.url == book.id.to_string()) {
                mangas.push(book.to_smanga());
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let url = format!(
            "{API_URL}/Book?select=*%2Cgenres%3A_BookGenre%28genre%3AGenre%28*%29%29&type={NOVELS_FILTER}&id=eq.{}",
            manga.url
        );
        let mut books = self.get_books(&url).await?;
        if books.is_empty() {
            return Err(SourceError::Other("Manga not found".to_owned()));
        }
        let mut details = books.remove(0).to_smanga_details();
        details.url.clone_from(&manga.url);
        Ok(details)
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let url = format!(
            "{API_URL}/Chapter?select=id,bookId,chapter,nama,created_at&bookId=eq.{}&order=chapter.desc",
            manga.url
        );
        let response = self.get(&url).await?;
        let chapters: Vec<ChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(chapters.iter().map(ChapterDto::to_schapter).collect())
    }

    async fn fetch_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let url = format!("{API_URL}/Chapter?select=id,bookId,isigambar&id=eq.{id}");
        let response = self.get(&url).await?;
        let chapters: Vec<ChapterDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(first) = chapters.first() else {
            return Err(SourceError::Other("Chapter not found".to_owned()));
        };
        let Some(images) = first
            .isigambar
            .as_deref()
            .filter(|images| !images.trim().is_empty())
        else {
            return Ok(Vec::new());
        };
        let urls: Vec<String> = serde_json::from_str(images).unwrap_or_default();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    fn build_filters() -> Vec<Filter> {
        vec![
            Filter::CheckBox {
                name: "Hanya yang memiliki chapter".to_owned(),
                default: false,
            },
            Filter::Select {
                name: "Tipe".to_owned(),
                values: TYPES.iter().map(|value| (*value).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES.iter().map(|value| (*value).to_owned()).collect(),
                default: 0,
            },
            Filter::Sort {
                name: "Urutkan".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: Some(ext_common::api::SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Group {
                name: "Genre".to_owned(),
                filters: GENRE_OPTIONS
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ]
    }
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, QUERY_SET).to_string()
}

fn selected_state(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

fn sort_state(filters: &[FilterChange], position: i32) -> Option<(usize, bool)> {
    let sort = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.sort_state.as_ref())?;
    Some((usize::try_from(sort.index).ok()?, sort.ascending))
}

fn group_checked(filters: &[FilterChange], position: i32, index: usize) -> bool {
    filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .any(|inner| {
            usize::try_from(inner.position).ok() == Some(index)
                && inner.check_box_state == Some(true)
        })
}

fn number_text(number: f32) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("completed" | "complete" | "oneshot") => COMPLETED,
        Some("ongoing") => ONGOING,
        _ => UNKNOWN,
    }
}

fn parse_local_datetime(raw: Option<&str>) -> i64 {
    let offset = chrono::FixedOffset::east_opt(JAKARTA_OFFSET_SECONDS);
    raw.and_then(|text| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok())
        .and_then(|date| offset?.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for Riztranslation {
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
        let offset = (page - 1) * PAGE_SIZE;
        let url = format!(
            "{API_URL}/Book?select=id,judul,cover&type={NOVELS_FILTER}&order=id.desc&offset={offset}&limit={PAGE_SIZE}"
        );
        let books = self.get_books(&url).await?;
        let has_next_page = books.len() == usize::try_from(PAGE_SIZE).unwrap_or(0);
        Ok(MangasPage {
            mangas: books.iter().map(BookDto::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_latest(page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters);
        let books = self.get_books(&url).await?;
        let has_next_page = books.len() == usize::try_from(PAGE_SIZE).unwrap_or(0);
        Ok(MangasPage {
            mangas: books.iter().map(BookDto::to_smanga).collect(),
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            self.fetch_details(&manga).await?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/detail/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/view/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.fetch_pages(chapter).await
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
    fn search_urls_follow_the_filter_positions() {
        let filters = vec![FilterChange {
            position: 1,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(
            Riztranslation::search_url(1, "", &filters),
            "https://uefnaojxivvxeamljskn.supabase.co/rest/v1/Book?select=id%2Cjudul%2Ccover&type=eq.Web%20Manga&order=updated_at.desc&offset=0&limit=20"
        );
    }

    #[test]
    fn search_urls_put_the_query_before_the_select() {
        assert_eq!(
            Riztranslation::search_url(2, "love", &[]),
            "https://uefnaojxivvxeamljskn.supabase.co/rest/v1/Book?judul=ilike.*love*&select=id%2Cjudul%2Ccover&type=not.ilike.*novel*&order=updated_at.desc&offset=20&limit=20"
        );
    }

    #[test]
    fn sort_filters_map_to_columns() {
        let filters = vec![FilterChange {
            position: 3,
            sort_state: Some(ext_common::api::SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        }];
        let url = Riztranslation::search_url(1, "", &filters);
        assert!(url.contains("order=judul.asc&"));
    }

    #[test]
    fn chapter_urls_join_the_book_and_id() {
        let chapter = ChapterDto {
            id: 177,
            book_id: 64,
            chapter: Some(0.0),
            nama: Some("Oneshot".to_owned()),
            created_at: Some("2026-11-16T10:45:44.093".to_owned()),
            isigambar: None,
        };
        let converted = chapter.to_schapter();
        assert_eq!(converted.url, "64/177");
        assert_eq!(converted.name, "Chapter 0 - Oneshot");
        assert_eq!(converted.chapter_number, 0.0);
        assert_eq!(converted.date_upload, 1_794_800_744_093);
    }

    #[test]
    fn missing_chapter_numbers_default_to_minus_one() {
        let chapter = ChapterDto {
            id: 1,
            book_id: 2,
            chapter: None,
            nama: None,
            created_at: None,
            isigambar: None,
        };
        let converted = chapter.to_schapter();
        assert_eq!(converted.name, "");
        assert_eq!(converted.chapter_number, -1.0);
        assert_eq!(converted.date_upload, 0);
    }

    #[test]
    fn statuses_follow_the_lowercase_names() {
        assert_eq!(parse_status(Some("Completed")), COMPLETED);
        assert_eq!(parse_status(Some("oneshot")), COMPLETED);
        assert_eq!(parse_status(Some("Ongoing")), ONGOING);
        assert_eq!(parse_status(None), UNKNOWN);
    }
}
