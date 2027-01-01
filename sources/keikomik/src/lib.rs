mod dto;
mod markdown;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterPageDto, ComicDto, ListDto, SeriesPageDto};
use crate::nextjs::has_fields;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 9_193_340_322_612_780_041;
const BASE_URL: &str = "https://keikomik.net";
const GENRES: &[&str] = &[
    "Action",
    "Fantasy",
    "Adventure",
    "Comedy",
    "Sci-Fi",
    "Romance",
    "Mystery",
    "Horror",
    "Slice of Life",
    "Supernatural",
    "Isekai",
];

pub struct Keikomik {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Keikomik {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Keikomik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Keikomik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn api_url(endpoint: &str) -> String {
        format!("{BASE_URL}/api/{endpoint}")
    }

    async fn get_document(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn fetch_list(
        &self,
        page: i32,
        sort: &str,
        genre: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!(
            "{}?page={page}&limit=18&sort={sort}&direction=desc",
            Self::api_url("list")
        );
        if let Some(genre) = genre {
            url.push_str("&genre=");
            url.push_str(&encode_query(genre));
        }
        let list: ListDto = self.parse_json(url).await?;
        Ok(MangasPage {
            mangas: list.data.into_iter().map(ComicDto::into_manga).collect(),
            has_next_page: list.has_next_page,
        })
    }

    async fn parse_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let body = self.get_document(url).await?;
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn next_js_value(
        &self,
        url: String,
        keys: &'static [&'static str],
    ) -> Result<serde_json::Value, SourceError> {
        let html = self.get_document(url).await?;
        nextjs::extract_next_js(&html, &has_fields(keys))?
            .ok_or_else(|| SourceError::Other("Next.js data not found".to_owned()))
    }
}

#[async_trait]
impl Source for Keikomik {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(page, "views", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(page, "UpdateAt", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let url = format!(
                "{}?q={}",
                Self::api_url("search"),
                encode_query(query.trim())
            );
            let list: Vec<ComicDto> = self.parse_json(url).await?;
            return Ok(MangasPage {
                mangas: list.into_iter().map(ComicDto::into_manga).collect(),
                has_next_page: false,
            });
        }
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let sort = if state == 0 { "views" } else { "UpdateAt" };
        let genre_state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state - 1).ok())
            .and_then(|index| GENRES.get(index).copied());
        self.fetch_list(page, sort, genre_state).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filters are ignored in a text search".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: vec!["Popular".to_owned(), "Latest update".to_owned()],
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: std::iter::once("All".to_owned())
                    .chain(GENRES.iter().map(|genre| (*genre).to_owned()))
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let value = self
            .next_js_value(format!("{BASE_URL}{}", manga.url), &["item", "komikList"])
            .await?;
        let page: SeriesPageDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapters = page.to_chapters();
        Ok(MangaUpdate {
            manga: page.into_manga(),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let value = self
            .next_js_value(format!("{BASE_URL}{}", chapter.url), &["subItem"])
            .await?;
        let page: ChapterPageDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(page
            .images()
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'!'
            | b'$'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b':'
            | b'@'
            | b'/'
            | b'?' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_keep_spaces_percent_encoded() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("two words"), "two%20words");
        assert_eq!(encode_query("a&b"), "a%26b");
    }
}
