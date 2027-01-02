mod date;
mod dto;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::date::parse_instant;
use crate::dto::{BrowseManga, BrowseResponse, ChapterImages, ChapterListResponse, MangaDetails};

#[cfg(target_arch = "wasm32")]
mod wasm;

pub const BASE_URL: &str = "https://toongrab.com";
const SOURCE_ID: i64 = 2_047_317_004_215_433_863;
const SOURCE_NAME: &str = "ToonGrab";
const POPULAR_SORT: &str = "Most Popular";

const STATUSES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
];

pub struct Toongrab {
    info: SourceInfo,
    net: Net,
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn browse_url(page: i32, sort: Option<&str>) -> String {
    let mut url = format!("{BASE_URL}/api/manga/browse?page={page}");
    if let Some(sort) = sort {
        url.push_str("&sort=");
        url.push_str(&encode_query(sort));
    }
    url
}

fn search_url(query: &str, page: i32, status: &str) -> String {
    let mut url = format!("{BASE_URL}/api/manga/browse?search={}", encode_query(query));
    url.push_str("&page=");
    url.push_str(&page.to_string());
    if !status.is_empty() {
        url.push_str("&status=");
        url.push_str(status);
    }
    url
}

fn status_value(filters: &[FilterChange]) -> &'static str {
    let state = filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    STATUSES.get(state).map_or("", |(_, value)| *value)
}

impl Toongrab {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn manga_list(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let response: BrowseResponse = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: response.data.iter().map(BrowseManga::to_smanga).collect(),
            has_next_page: response.has_next_page(page),
        })
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let base = format!("{BASE_URL}/api/manga/{}", manga.url);
        let first: ChapterListResponse =
            self.get_json(format!("{base}/chapters?limit=100")).await?;
        let mut chapters = first.chapters;
        for page in 2..=first.total_pages {
            let more: ChapterListResponse = self
                .get_json(format!("{base}/chapters?limit=100&page={page}"))
                .await?;
            chapters.extend(more.chapters);
        }
        Ok(chapters
            .iter()
            .map(|chapter| {
                chapter.to_schapter(&manga.url, parse_instant(chapter.created_at.as_deref()))
            })
            .collect())
    }

    fn chapter_page_url(chapter: &SChapter) -> Result<String, SourceError> {
        let segments: Vec<&str> = chapter.url.trim_start_matches('/').split('/').collect();
        let malformed = || SourceError::Other(format!("Malformed chapter URL: {}", chapter.url));
        let Some(slug) = segments.get(1) else {
            return Err(malformed());
        };
        let Some(encoded) = segments.get(2) else {
            return Err(malformed());
        };
        let number = encoded.strip_prefix("chapter-").unwrap_or(encoded);
        Ok(format!("{BASE_URL}/api/manga/{slug}/chapter/{number}"))
    }
}

#[async_trait]
impl Source for Toongrab {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: ext_common::api::PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(browse_url(page, Some(POPULAR_SORT)), page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(browse_url(page, None), page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(query, page, status_value(filters));
        self.manga_list(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            let details: MangaDetails = self
                .get_json(format!("{BASE_URL}/api/manga/{}", manga.url))
                .await?;
            details.to_smanga(&manga.url)
        } else {
            manga.clone()
        };
        if fetch_details {
            updated.initialized = true;
        }
        let chapter_list = if fetch_chapters {
            self.chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_page_url(chapter)?;
        let response: ChapterImages = self.get_json(url).await?;
        Ok(response
            .images
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn browse_urls_put_the_page_first() {
        assert_eq!(
            browse_url(1, Some(POPULAR_SORT)),
            "https://toongrab.com/api/manga/browse?page=1&sort=Most%20Popular"
        );
        assert_eq!(
            browse_url(2, None),
            "https://toongrab.com/api/manga/browse?page=2"
        );
    }

    #[test]
    fn search_urls_always_send_the_query_and_page() {
        assert_eq!(
            search_url("love", 1, ""),
            "https://toongrab.com/api/manga/browse?search=love&page=1"
        );
        assert_eq!(
            search_url("", 1, "Completed"),
            "https://toongrab.com/api/manga/browse?search=&page=1&status=Completed"
        );
        assert_eq!(
            search_url("a b", 3, "Hiatus"),
            "https://toongrab.com/api/manga/browse?search=a%20b&page=3&status=Hiatus"
        );
    }

    #[test]
    fn chapter_pages_are_built_from_the_stored_url() {
        let chapter = SChapter {
            url: "/manga/god-of-martial-arts/chapter-1265".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            Toongrab::chapter_page_url(&chapter).ok().as_deref(),
            Some("https://toongrab.com/api/manga/god-of-martial-arts/chapter/1265")
        );
        let single = SChapter {
            url: "manga/god-of-martial-arts/chapter-1".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            Toongrab::chapter_page_url(&single).ok().as_deref(),
            Some("https://toongrab.com/api/manga/god-of-martial-arts/chapter/1")
        );
        let malformed = SChapter {
            url: "/manga/only".to_owned(),
            ..SChapter::default()
        };
        assert!(Toongrab::chapter_page_url(&malformed).is_err());
    }

    #[test]
    fn status_filters_read_the_change_at_position_zero() {
        let change = |state: i32| FilterChange {
            position: 0,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(status_value(&[]), "");
        assert_eq!(status_value(&[change(1)]), "Ongoing");
        assert_eq!(status_value(&[change(2)]), "Completed");
        assert_eq!(status_value(&[change(3)]), "Hiatus");
        assert_eq!(status_value(&[change(0)]), "");
    }
}
