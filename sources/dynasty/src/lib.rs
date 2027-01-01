mod dto;
mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::{Ordering, Reverse};
use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterPaginatedResponse, MangaDto, MangaPaginatedResponse, PageDto, instant_ms};
use crate::filters::{filter_list, genre_slug, sort_slug};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhuako.net";
const SOURCE_ID: i64 = 1_788_469_981_763_672_104;
const PAGE_LIMIT: i32 = 20;
const CHAPTER_LIMIT: i32 = 100;
const ACCEPT_JSON: &str = "application/json, text/plain, */*";

pub struct Dynasty {
    info: SourceInfo,
    net: Net,
}

impl Dynasty {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Dynasty".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Dynasty ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Accept", ACCEPT_JSON))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json from {url}: {error}")))
    }

    async fn list_at(&self, url: &str, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let parsed: MangaPaginatedResponse = self.read(url).await?;
        let mut mangas: Vec<&MangaDto> = parsed
            .data
            .iter()
            .filter(|manga| !manga.is_novel())
            .collect();
        match sort {
            "popular" => mangas.sort_by_key(|manga| Reverse(manga.views())),
            "newest" => {
                mangas.sort_by_key(|manga| Reverse(instant_ms(manga.updated_at.as_deref())));
            }
            "rating" => mangas.sort_by(|a, b| {
                b.rating()
                    .partial_cmp(&a.rating())
                    .unwrap_or(Ordering::Equal)
            }),
            "az" => mangas.sort_by(|a, b| Ord::cmp(a.title(), b.title())),
            _ => {}
        }
        Ok(MangasPage {
            mangas: mangas.iter().map(|manga| manga.to_smanga()).collect(),
            has_next_page: page < parsed.total_pages,
        })
    }

    async fn fetch_details(&self, manga_id: &str) -> Result<SManga, SourceError> {
        let url = format!("{BASE_URL}/api/mangas/{manga_id}");
        let value: serde_json::Value = self.read(&url).await?;
        let data = match value {
            serde_json::Value::Object(mut map) if map.contains_key("data") => {
                map.remove("data").unwrap_or(serde_json::Value::Null)
            }
            other @ (serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::String(_)
            | serde_json::Value::Array(_)
            | serde_json::Value::Object(_)) => other,
        };
        let manga: MangaDto = serde_json::from_value(data)
            .map_err(|error| SourceError::Other(format!("invalid manga json: {error}")))?;
        Ok(manga.to_smanga())
    }

    async fn fetch_chapter_list(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{BASE_URL}/api/chapters/paginated?manga_id={manga_id}&page={page}&limit={CHAPTER_LIMIT}&sort=desc"
            );
            let parsed: ChapterPaginatedResponse = self.read(&url).await?;
            let total_pages = parsed.total_pages;
            chapters.extend(parsed.chapters.iter().map(dto::ChapterDto::to_schapter));
            page += 1;
            if page > total_pages {
                break;
            }
        }
        Ok(chapters)
    }
}

#[must_use]
pub fn list_url(sort: &str, page: i32) -> String {
    format!("{BASE_URL}/api/mangas?page={page}&limit={PAGE_LIMIT}&sort={sort}")
}

#[must_use]
pub fn search_url(page: i32, query: &str, sort: &str, genre: Option<&str>) -> String {
    let mut url = format!("{BASE_URL}/api/mangas?page={page}&limit={PAGE_LIMIT}");
    if query.trim().is_empty() {
        if let Some(genre) = genre {
            let _formatted = write!(url, "&genre={genre}");
        }
    } else {
        let _formatted = write!(url, "&search={}", encode_query(query));
    }
    let _formatted = write!(url, "&sort={sort}");
    url
}

#[must_use]
pub fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[must_use]
pub fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}/api/chapter-pages?chapter_id={}", chapter.url)
}

fn selected(filters: &[FilterChange], position: i32, default: usize) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default)
}

#[async_trait]
impl Source for Dynasty {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        self.list_at(&list_url("popular", page), page, "popular")
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_at(&list_url("newest", page), page, "newest")
            .await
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
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let sort = sort_slug(selected(filters, 0, 0));
        let genre = if query.trim().is_empty() {
            genre_slug(selected(filters, 1, 0))
        } else {
            None
        };
        let url = search_url(page, query, sort, genre);
        self.list_at(&url, page, sort).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga.url.split('|').next().unwrap_or(&manga.url).to_owned();
        let details = if fetch_details {
            self.fetch_details(&manga_id).await?
        } else {
            manga
        };
        let chapter_list = if fetch_chapters {
            self.fetch_chapter_list(&manga_id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            let slug = manga.url.split_once('|').map_or("", |(_, slug)| slug);
            if slug.is_empty() {
                BASE_URL.to_owned()
            } else {
                format!("{BASE_URL}/manga/{slug}")
            }
        });
        Ok((
            manga_url,
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages: Vec<PageDto> = self.read(&chapter_url(chapter)).await?;
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image_url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
    fn list_urls_carry_the_requested_sort() {
        assert_eq!(
            list_url("popular", 2),
            "https://manhuako.net/api/mangas?page=2&limit=20&sort=popular"
        );
    }

    #[test]
    fn search_urls_drop_the_genre_when_there_is_a_query() {
        assert_eq!(
            search_url(1, "love", "newest", Some("accion")),
            "https://manhuako.net/api/mangas?page=1&limit=20&search=love&sort=newest"
        );
        assert_eq!(
            search_url(1, "", "az", Some("accion")),
            "https://manhuako.net/api/mangas?page=1&limit=20&genre=accion&sort=az"
        );
        assert_eq!(
            search_url(1, "", "newest", None),
            "https://manhuako.net/api/mangas?page=1&limit=20&sort=newest"
        );
    }

    #[test]
    fn filter_states_map_to_the_site_slugs() {
        assert_eq!(sort_slug(0), "newest");
        assert_eq!(sort_slug(1), "popular");
        assert_eq!(sort_slug(2), "rating");
        assert_eq!(sort_slug(3), "az");
        assert_eq!(sort_slug(9), "popular");
        assert_eq!(genre_slug(0), None);
        assert_eq!(genre_slug(1), Some("accion"));
        assert_eq!(genre_slug(99), None);
    }

    #[test]
    fn manga_entries_carry_the_id_and_slug() {
        let manga: MangaDto = serde_json::from_str(
            r#"{"id": 301, "title": "Emperador Demoniaco", "slug": "emperador-magico",
                "cover_image": "https://img.manhuako.net/covers/x.webp", "author": " ",
                "type": "manhua", "status": "ongoing", "views": 3, "rating": 4.5}"#,
        )
        .expect("manga");
        let smanga = manga.to_smanga();
        assert_eq!(smanga.url, "301|emperador-magico");
        assert_eq!(smanga.genre.as_deref(), Some("Manhua"));
        assert_eq!(smanga.status, 1);
        assert_eq!(smanga.author, None);
        assert!(!manga.is_novel());
    }

    #[test]
    fn chapter_names_join_number_and_title() {
        let chapter: crate::dto::ChapterDto =
            serde_json::from_str(r#"{"id": 7, "number": 945, "title": ""}"#).expect("chapter");
        let schapter = chapter.to_schapter();
        assert_eq!(schapter.url, "7");
        assert_eq!(schapter.name, "Capítulo 945");
    }
}
