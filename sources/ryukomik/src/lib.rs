#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod parse;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use regex::Regex;
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::ListResponseDto;
use crate::filters::{
    GENRE_OPTIONS, GENRE_POSITION, LETTER_OPTIONS, LETTER_POSITION, ORDER_OPTIONS, ORDER_POSITION,
    STATUS_OPTIONS, STATUS_POSITION, TYPE_OPTIONS, TYPE_POSITION, filters, selected,
};
use crate::parse::{parse_chapters, parse_cover_cards, parse_manga_details};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ryukomik.com";
const SOURCE_ID: i64 = 8_514_921_831_398_456_146;
const SEARCH_SOURCES: [&str; 5] = ["project", "komiku", "kiryuu", "komikid", "josei"];

const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

static IMAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\\?"images\\?"\s*:\s*(\[[^\]]+\])"#).ok());

pub struct Ryukomik {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Ryukomik {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ryukomik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ryukomik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn api_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .map(|host| format!("https://api.{host}"))
            .and_then(|api| Url::parse(&api).ok())
            .ok_or_else(|| SourceError::Other("invalid base url".to_owned()))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((doc, base))
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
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
        let Some(host) = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned))
        else {
            return Ok(None);
        };
        if url.host_str() != Some(host.as_str()) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.len() < 3 || *segments.first().ok_or(SourceError::NotFound)? != "komik" {
            return Ok(None);
        }
        self.manga_by_url_result(url).await
    }

    async fn manga_by_url_result(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await;
        let Ok(response) = response else {
            return Ok(None);
        };
        let Ok(response) = response.success() else {
            return Ok(None);
        };
        let doc = Html::parse_document(&response.text());
        let Ok(base) = Url::parse(&response.url) else {
            return Ok(None);
        };
        Ok(parse_manga_details(&doc, &base).ok())
    }

    async fn catalog(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url()?;
        url.set_path("/komiku/list");
        let mut pairs: Vec<(&str, String)> = vec![("page", page.to_string())];
        pairs.extend(params.iter().map(|(key, value)| (*key, value.clone())));
        url.set_query(Some(&query_pairs(&pairs)));
        let response: ListResponseDto = self.read(url.as_str()).await?;
        Ok(page_from(response, "komiku"))
    }

    async fn search_source(&self, source: &str, query: &str) -> Result<Vec<SManga>, SourceError> {
        let mut url = if source == "project" {
            Url::parse(&format!("{BASE_URL}/api/project/search"))
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?
        } else {
            let mut api = Self::api_url()?;
            api.set_path(&format!("/{source}/search"));
            api
        };
        url.set_query(Some(&query_pairs(&[("q", query.to_owned())])));
        let response: ListResponseDto = self.read(url.as_str()).await?;
        Ok(response
            .data
            .iter()
            .filter_map(|item| item.to_smanga(source))
            .collect())
    }
}

fn page_from(response: ListResponseDto, default_source: &str) -> MangasPage {
    let mangas: Vec<SManga> = response
        .data
        .iter()
        .filter_map(|item| item.to_smanga(default_source))
        .collect();
    let has_next_page = response
        .meta
        .is_some_and(|meta| meta.current_page < meta.total_pages);
    MangasPage {
        mangas,
        has_next_page,
    }
}

fn query_pairs(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{key}={}", utf8_percent_encode(value, QUERY_ENCODE_SET)))
        .collect::<Vec<_>>()
        .join("&")
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

#[async_trait]
impl Source for Ryukomik {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters())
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
        self.catalog(page, &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        Ok(MangasPage {
            mangas: parse_cover_cards(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let mut mangas: Vec<SManga> = Vec::new();
            for source in SEARCH_SOURCES {
                for manga in self.search_source(source, query).await? {
                    if !mangas.iter().any(|known| known.url == manga.url) {
                        mangas.push(manga);
                    }
                }
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let genre = selected(changes, GENRE_POSITION, &GENRE_OPTIONS);
        if !genre.is_empty() {
            if page > 1 {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            }
            let (doc, base) = self.get_doc(&format!("{BASE_URL}/genre/{genre}")).await?;
            return Ok(MangasPage {
                mangas: parse_cover_cards(&doc, &base)?,
                has_next_page: false,
            });
        }
        let mut params: Vec<(&str, String)> = Vec::new();
        let selections = [
            ("tipe", TYPE_POSITION, &TYPE_OPTIONS[..]),
            ("orderby", ORDER_POSITION, &ORDER_OPTIONS[..]),
            ("huruf", LETTER_POSITION, &LETTER_OPTIONS[..]),
            ("status", STATUS_POSITION, &STATUS_OPTIONS[..]),
        ];
        for (key, position, options) in selections {
            let value = selected(changes, position, options);
            if !value.is_empty() {
                params.push((key, value));
            }
        }
        self.catalog(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, &base)?;
        let now_ms = (self.now)();
        let chapters = parse_chapters(&doc, &base, now_ms)?;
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
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(chapter_url(chapter)))
            .await?
            .success()?;
        let html = response.text();
        let Some(captures) = IMAGES_RE
            .as_ref()
            .and_then(|regex| regex.captures(&html))
            .and_then(|captures| captures.get(1))
        else {
            return Ok(Vec::new());
        };
        let json = captures
            .as_str()
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
        let images: Vec<String> = serde_json::from_str(&json)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(absolute_image(&image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

fn absolute_image(image: &str) -> String {
    if image.starts_with("http://") || image.starts_with("https://") {
        return image.to_owned();
    }
    format!(
        "{}/{}",
        BASE_URL.trim_end_matches('/'),
        image.trim_start_matches('/')
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_urls_are_made_absolute_against_the_site() {
        assert_eq!(
            absolute_image("https://cdn.example/a.webp"),
            "https://cdn.example/a.webp"
        );
        assert_eq!(
            absolute_image("/upload/a.webp"),
            "https://ryukomik.com/upload/a.webp"
        );
    }

    #[test]
    fn the_api_host_is_derived_from_the_site_host() {
        assert_eq!(
            Ryukomik::api_url().unwrap().as_str(),
            "https://api.ryukomik.com/"
        );
    }

    #[test]
    fn list_responses_report_the_next_page_from_meta() {
        let response: ListResponseDto =
            serde_json::from_str(r#"{"data":[],"meta":{"currentPage":1,"totalPages":3}}"#).unwrap();
        assert!(page_from(response, "komiku").has_next_page);
        let response: ListResponseDto =
            serde_json::from_str(r#"{"data":[],"meta":{"currentPage":3,"totalPages":3}}"#).unwrap();
        assert!(!page_from(response, "komiku").has_next_page);
        let response: ListResponseDto = serde_json::from_str(r#"{"data":[]}"#).unwrap();
        assert!(!page_from(response, "komiku").has_next_page);
    }
}
