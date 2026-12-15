#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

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
use url::form_urlencoded::byte_serialize;

use crate::dto::{ChaptersDto, ListDto, MediaDto, PageDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://streamex.hn";
const API_PATH: &str = "/api/manga";
const IMAGE_PROXY_PATH: &str = "/api/manga-image";
const LISTS: &[(&str, &str)] = &[
    ("Most popular", "popular"),
    ("Trending", "trending"),
    ("Top rated", "top-rated"),
];

pub struct Streamexunoriginal {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Streamexunoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_588_902_933_476_711_975,
                name: "StreameX (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("StreameX (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, request: Request) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn get_list(&self, list: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}{API_PATH}/{list}?page={page}");
        self.get_json::<ListDto>(Request::get(url))
            .await?
            .into_mangas_page()
    }

    async fn get_details(&self, id: &str) -> Result<SManga, SourceError> {
        let url = format!("{BASE_URL}{API_PATH}/info/{id}");
        self.get_json::<MediaDto>(Request::get(url))
            .await?
            .into_manga()
    }

    async fn get_chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let url = format!("{BASE_URL}{API_PATH}/chapters?id={id}");
        let dto: ChaptersDto = self.get_json(Request::get(url)).await?;
        Ok(dto
            .chapters
            .into_iter()
            .map(|chapter| chapter.into_chapter(id))
            .collect())
    }
}

fn query_value(value: &str) -> String {
    byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn select_index(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position && change.select_state.is_some())
        .and_then(|change| usize::try_from(change.select_state?).ok())
        .unwrap_or_default()
}

fn list_value(filters: &[FilterChange]) -> &'static str {
    LISTS
        .get(select_index(filters, 1))
        .map_or("popular", |(_, value)| value)
}

fn chapter_id(chapter_url: &str) -> Result<String, SourceError> {
    let url =
        Url::parse(chapter_url).map_err(|error| SourceError::Other(format!("url: {error}")))?;
    url.query_pairs()
        .find(|(key, _)| key == "chapterId")
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| SourceError::Other("chapter url without chapterId".to_owned()))
}

#[async_trait]
impl Source for Streamexunoriginal {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "The list is ignored when searching by title".to_owned(),
            },
            Filter::Select {
                name: "List".to_owned(),
                values: LISTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list("popular", page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if query.is_empty() {
            return self.get_list(list_value(filters), page).await;
        }
        let url = format!(
            "{BASE_URL}{API_PATH}/search?query={}&page={page}",
            query_value(query)
        );
        self.get_json::<ListDto>(Request::get(url))
            .await?
            .into_mangas_page()
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.clone();
        let details = if fetch_details {
            self.get_details(&manga.url).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.get_chapters(&id).await?
        } else {
            chapters
        };
        let details = SManga {
            initialized: true,
            ..details
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let chapter_id = chapter_id(&chapter_url)?;
        let url = format!(
            "{BASE_URL}{API_PATH}/pages?chapterId={}",
            query_value(&chapter_id)
        );
        let request = Request::get(url).header("Referer", chapter_url);
        let response = self.net.send(request).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("url: {error}")))?;
        let proxy = base
            .join(IMAGE_PROXY_PATH)
            .map_err(|error| SourceError::Other(format!("url: {error}")))?;
        let pages: Vec<PageDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{proxy}?url={}", query_value(&page.img))),
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page without image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _ = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_encode_spaces_as_percent_twenty() {
        assert_eq!(query_value("a b+c"), "a%20b%2Bc");
    }

    #[test]
    fn chapter_id_comes_from_the_chapter_url() -> Result<(), SourceError> {
        let url = "https://streamex.hn/manga/read/12?chapterId=abc123";
        assert_eq!(chapter_id(url)?, "abc123");
        assert!(chapter_id("https://streamex.hn/manga/read/12").is_err());
        Ok(())
    }

    #[test]
    fn unknown_list_selection_falls_back_to_popular() {
        assert_eq!(list_value(&[]), "popular");
        let trending = FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(list_value(&[trending]), "trending");
    }
}
