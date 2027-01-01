#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod graphql;
mod queries;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{EntriesResponse, EntryResponse, Genre, GenresResponse};
use crate::queries::{ENTRIES_QUERY, ENTRY_QUERY, GENRES_QUERY, PAGES_QUERY};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rehanman.com";
const API_URL: &str = "https://api.rehanman.com/manga-graphql";
const CDN_URL: &str = "https://img.rehanman.com/uploads/data/china18sky";
const SOURCE_ID: i64 = 3_287_185_930_964_993_142;
const SOURCE_NAME: &str = "Rehanman";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const GENRE_HINT: &str = "文字搜索时忽略分类";
const GENRE_GROUP: usize = 1;
const PAGE_LIMIT: i32 = 30;
const GENRE_LIMIT: i32 = 100;

pub struct Rehanman {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl Rehanman {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres.lock().ok().and_then(|genres| genres.clone())
    }

    fn store_genres(&self, genres: Vec<Genre>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn post(&self, body: String) -> Result<Vec<u8>, SourceError> {
        let response = self
            .net
            .send(
                Request::post(API_URL, body.into_bytes())
                    .header("Content-Type", "application/json"),
            )
            .await?
            .success()?;
        Ok(response.body)
    }

    async fn entries(
        &self,
        page: i32,
        kind: &str,
        key: Option<&str>,
        genre: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let body = graphql::entries_body(ENTRIES_QUERY, kind, key, genre, page, PAGE_LIMIT)?;
        let payload: EntriesResponse = graphql::parse(&self.post(body).await?)?;
        Ok(MangasPage {
            mangas: payload
                .entries
                .docs
                .iter()
                .map(|entry| entry.to_smanga(CDN_URL))
                .collect(),
            has_next_page: page < payload.entries.total_pages,
        })
    }

    async fn entry(&self, query: &str, id: &str) -> Result<dto::Entry, SourceError> {
        let body = graphql::entry_body(query, id)?;
        let payload: EntryResponse = graphql::parse(&self.post(body).await?)?;
        payload
            .entry
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
    }

    fn genre_uid(&self, changes: &[FilterChange]) -> Option<String> {
        let state = changes
            .iter()
            .find(|change| usize::try_from(change.position) == Ok(GENRE_GROUP))
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())?;
        let genres = self.cached_genres()?;
        genres
            .get(state.checked_sub(1)?)
            .map(|genre| genre.uid.clone())
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let body = graphql::genres_body(GENRES_QUERY, GENRE_LIMIT)?;
        let payload: GenresResponse = graphql::parse(&self.post(body).await?)?;
        let genres: Vec<Genre> = payload
            .genres
            .into_iter()
            .filter(|genre| !genre.uid.trim().is_empty())
            .collect();
        self.store_genres(genres.clone());
        Ok(genres)
    }

    fn genre_filter(genres: &[Genre]) -> Filter {
        let mut values = vec!["全部".to_owned()];
        values.extend(genres.iter().map(|genre| genre.name.clone()));
        Filter::Select {
            name: "分类".to_owned(),
            values,
            default: 0,
        }
    }

    fn chapter_target(chapter: &SChapter) -> Result<(&str, i32), SourceError> {
        let path = chapter
            .url
            .strip_prefix("/webtoon/")
            .unwrap_or(&chapter.url);
        let mut parts = path.split('/');
        let id = parts
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
        parts
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter volume".to_owned()))?;
        let number = parts
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let index = number
            .strip_prefix("ch-")
            .and_then(|value| value.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other(format!("invalid chapter number {number}")))?;
        Ok((id, index - 1))
    }
}

#[async_trait]
impl Source for Rehanman {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(vec![
                Filter::Header {
                    name: GENRE_HINT.to_owned(),
                },
                Self::genre_filter(&genres),
            ]);
        }
        let _preload = self.load_genres().await;
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        self.entries(page, "new", None, None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self.entries(page, "search", Some(query.trim()), None).await;
        }
        if let Some(genre) = self.genre_uid(changes) {
            return self.entries(page, "genres", None, Some(&genre)).await;
        }
        self.entries(page, "new", None, None).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let entry = self.entry(ENTRY_QUERY, &manga.url).await?;
        let mut updated = entry.to_smanga(CDN_URL);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: entry.to_schapter_list(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/webtoon/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (id, index) = Self::chapter_target(chapter)?;
        let entry = self.entry(PAGES_QUERY, id).await?;
        Ok(entry
            .chapter_images(index)
            .iter()
            .enumerate()
            .map(|(position, path)| Page {
                index: i32::try_from(position).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{CDN_URL}/{path}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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
    fn reads_chapter_targets_from_the_url() {
        let chapter = SChapter {
            url: "/webtoon/5701609/00/ch-21".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(Rehanman::chapter_target(&chapter).unwrap(), ("5701609", 20));
        assert!(Rehanman::chapter_target(&SChapter::default()).is_err());
    }

    #[test]
    fn formats_instant_dates() {
        assert_eq!(
            dto::parse_instant(Some("2026-12-05T19:38:48.749Z")),
            1_796_499_528_749
        );
        assert_eq!(dto::parse_instant(None), 0);
    }
}
