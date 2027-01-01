mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterGetRequest, ChapterGetResponse, ChapterListRequest, ChapterListResponse, MANGA_ID_MEMO,
    MangaGetRequest, MangaGetResponse, MangaListRequest, MangaListResponse,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangamelon.com";
const API_BASE: &str = "https://api.mangamelon.com";
const PAGE_SIZE: i32 = 36;
const CHAPTER_LIMIT: i32 = 1000;
const SORT_OPTIONS: &[&str] = &["Latest", "Hot", "Top Rated", "New"];
const SORT_VALUES: &[&str] = &["latest", "popular", "rating", "newest"];
const SORT_POSITION: i32 = 0;
const GENRE_POSITION: i32 = 1;
const GENRE_OPTIONS: &[&str] = &[
    "All",
    "Action",
    "Adult",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Mystery",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-Fi",
    "Seinen",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Tragedy",
    "Yaoi",
    "Yuri",
    "Doujinshi",
    "Manhua",
    "Manhwa",
    "Shotacon",
    "Wuxia",
    "Gore",
];

pub struct Mangamelon {
    info: SourceInfo,
    net: Net,
}

impl Mangamelon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_505_916_148_185_744_347,
                name: "MangaMelon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaMelon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn api<T: serde::Serialize>(&self, path: &str, body: &T) -> Result<Vec<u8>, SourceError> {
        let raw = serde_json::to_string(body)
            .map_err(|error| SourceError::Other(format!("invalid request body: {error}")))?;
        let encoded = form_value(base64_encode(raw.as_bytes()).as_bytes());
        let body = format!("data={encoded}&sessionid=");
        let request = Request::post(format!("{API_BASE}/{path}"), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded");
        Ok(self.net.send(request).await?.success()?.body)
    }

    async fn fetch_manga_page(
        &self,
        search: &str,
        genre: &str,
        sort: &str,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let skip = (page - 1) * PAGE_SIZE;
        let body = MangaListRequest {
            search: search.to_owned(),
            genre: genre.to_owned(),
            lang: "en".to_owned(),
            sort: sort.to_owned(),
            include_nsfw: true,
            limit: PAGE_SIZE,
            skip,
        };
        let response = self.api("api/manga/list", &body).await?;
        let parsed: MangaListResponse = serde_json::from_slice(&response)
            .map_err(|error| SourceError::Other(format!("invalid manga list JSON: {error}")))?;
        let mangas: Vec<SManga> = parsed.list.iter().map(dto::MangaDto::to_s_manga).collect();
        let has_next_page = if parsed.total > 0 {
            skip + i32::try_from(mangas.len()).unwrap_or(i32::MAX)
                < i32::try_from(parsed.total).unwrap_or(i32::MAX)
        } else {
            mangas.len() >= usize::try_from(PAGE_SIZE).unwrap_or_default()
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_manga_details(&self, manga_id: &str) -> Result<SManga, SourceError> {
        let body = MangaGetRequest {
            target: manga_id.to_owned(),
            with_reviews: false,
        };
        let response = self.api("api/manga/get", &body).await?;
        let parsed: MangaGetResponse = serde_json::from_slice(&response)
            .map_err(|error| SourceError::Other(format!("invalid manga JSON: {error}")))?;
        Ok(parsed.manga.to_s_manga())
    }

    async fn fetch_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut skip = 0;
        loop {
            let body = ChapterListRequest {
                target: manga_id.to_owned(),
                status: 0,
                limit: CHAPTER_LIMIT,
                skip,
                pending: String::new(),
                force: true,
            };
            let response = self.api("api/chapter/list", &body).await?;
            let parsed: ChapterListResponse =
                serde_json::from_slice(&response).map_err(|error| {
                    SourceError::Other(format!("invalid chapter list JSON: {error}"))
                })?;
            let count = i32::try_from(parsed.chapters.len()).unwrap_or(i32::MAX);
            chapters.extend(parsed.chapters);
            skip += count;
            if count != CHAPTER_LIMIT {
                break;
            }
        }
        chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.seq()));
        Ok(chapters
            .iter()
            .map(|chapter| chapter.to_s_chapter(manga_id))
            .collect())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let manga_id = chapter
            .memo
            .get(MANGA_ID_MEMO)
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{BASE_URL}/chapter/{manga_id}/{}", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let manga_id = match segments.first().copied() {
            Some("manga") if segments.len() >= 2 => {
                *segments.get(1).ok_or(SourceError::NotFound)?
            }
            Some("chapter") if segments.len() >= 3 => {
                *segments.get(1).ok_or(SourceError::NotFound)?
            }
            _ => return Ok(None),
        };
        Ok(Some(self.fetch_manga_details(manga_id).await?))
    }
}

fn base64_encode(input: &[u8]) -> String {
    STANDARD.encode(input)
}

fn form_value(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(*byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[must_use]
pub fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn sort_value(filters: &[FilterChange]) -> String {
    let selection = filters
        .iter()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
    usize::try_from(selection.index)
        .ok()
        .and_then(|index| SORT_VALUES.get(index))
        .map_or("latest", |value| *value)
        .to_owned()
}

fn genre_value(filters: &[FilterChange]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == GENRE_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    match state {
        0 => String::new(),
        index => GENRE_OPTIONS
            .get(index)
            .map_or_else(String::new, |value| (*value).to_owned()),
    }
}

#[async_trait]
impl Source for Mangamelon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Sort".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: None,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRE_OPTIONS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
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
        self.fetch_manga_page("", "", "popular", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_page("", "", "latest", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_value(filters);
        let genre = genre_value(filters);
        self.fetch_manga_page(query, &genre, &sort, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated_manga = if fetch_details {
            self.fetch_manga_details(&manga.url).await?
        } else {
            manga.clone()
        };
        updated_manga.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = ChapterGetRequest {
            target: chapter.url.clone(),
            all: true,
        };
        let response = self.api("api/chapter/get", &body).await?;
        let parsed: ChapterGetResponse = serde_json::from_slice(&response)
            .map_err(|error| SourceError::Other(format!("invalid chapter JSON: {error}")))?;
        let mut pages: Vec<&dto::PageDto> = parsed.chapter.pages.iter().collect();
        pages.sort_by_key(|page| page.seq);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
    fn request_bodies_are_base64_json_form_fields() {
        let body = MangaGetRequest {
            target: "abc".to_owned(),
            with_reviews: false,
        };
        let raw = serde_json::to_string(&body).unwrap();
        assert_eq!(raw, r#"{"target":"abc","withReviews":false}"#);
        assert_eq!(
            base64_encode(raw.as_bytes()),
            "eyJ0YXJnZXQiOiJhYmMiLCJ3aXRoUmV2aWV3cyI6ZmFsc2V9"
        );
        assert_eq!(form_value(b"a+/="), "a%2B%2F%3D");
    }

    #[test]
    fn sort_and_genre_default_to_the_first_option() {
        assert_eq!(sort_value(&[]), "latest");
        assert_eq!(genre_value(&[]), "");
        let change = FilterChange {
            position: SORT_POSITION,
            sort_state: Some(SortSelection {
                index: 2,
                ascending: false,
            }),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[change]), "rating");
        let genre = FilterChange {
            position: GENRE_POSITION,
            select_state: Some(33),
            ..FilterChange::default()
        };
        assert_eq!(genre_value(&[genre]), "Yaoi");
    }

    #[test]
    fn chapter_urls_put_the_memo_id_before_the_chapter_id() {
        let mut memo = serde_json::Map::new();
        memo.insert(MANGA_ID_MEMO.to_owned(), Value::from("E46a7z53"));
        let chapter = SChapter {
            url: "eGKHaUCs".to_owned(),
            memo,
            ..SChapter::default()
        };
        assert_eq!(
            Mangamelon::chapter_url(&chapter),
            "https://mangamelon.com/chapter/E46a7z53/eGKHaUCs"
        );
    }
}
