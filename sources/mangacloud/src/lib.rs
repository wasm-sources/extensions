#[cfg(target_arch = "wasm32")]
mod wasm;

mod firestore;
mod markdown;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::firestore::{Document, Page as FirestorePage};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangacloud.online";
const SOURCE_ID: i64 = 1_630_897_072_449_336_068;
const PROJECT_ID: &str = "ninja-brew-crew-4d79c";
const API_KEY: &str = "AIzaSyAvdmgz_r_d89Eo8JBs9vAjUAJR451bMYU";
const COLLECTION: &str = "cloudmangas";
const PAGE_SIZE: i32 = 20;
const SEARCH_PAGE_SIZE: i32 = 300;
const CHAPTER_PAGE_SIZE: i32 = 1000;
const FILTER_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";

const SORT_NAMES: &[&str] = &["الأشهر", "آخر التحديثات", "إضافات جديدة"];
const SORT_ORDERS: &[Option<&str>] = &[None, Some("updatedAt desc"), Some("createdAt desc")];
const STATUS_NAMES: &[&str] = &["الكل", "مستمر", "مكتمل"];
const STATUS_VALUES: &[Option<&str>] = &[None, Some("مستمر"), Some("مكتمل")];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
struct Manga {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "alternativeTitles")]
    alternative_titles: Vec<String>,
}

#[derive(Deserialize)]
struct Chapter {
    #[serde(default, rename = "chapterNumber")]
    chapter_number: Option<f64>,
    #[serde(default, rename = "updatedAt")]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct Pages {
    #[serde(default)]
    pages: Vec<String>,
}

impl Manga {
    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        let contains = |value: &str| value.to_lowercase().contains(&query);
        self.title.as_deref().is_some_and(contains)
            || self.alternative_titles.iter().any(|title| contains(title))
            || self.genres.iter().any(|genre| contains(genre))
            || self.description.as_deref().is_some_and(contains)
    }

    fn to_smanga(&self, id: &str) -> Option<SManga> {
        let title = self.title.clone()?;
        Some(SManga {
            url: id.to_owned(),
            title: Some(title.clone()),
            thumbnail_url: self.cover_image.clone(),
            description: markdown::build(
                self.description.as_deref(),
                Some(&title),
                &self.alternative_titles,
            ),
            author: self.author.clone(),
            artist: self.artist.clone(),
            genre: Some(self.genres.join(", ")),
            status: match self.status.as_deref() {
                Some("مستمر") => STATUS_ONGOING,
                Some("مكتمل") => STATUS_COMPLETED,
                Some("متروك" | "متروكة") => 7,
                Some("معلق") => STATUS_ON_HIATUS,
                _ => STATUS_UNKNOWN,
            },
            alt_titles: self
                .alternative_titles
                .iter()
                .filter(|alt| *alt != &title)
                .cloned()
                .collect(),
            initialized: true,
            ..SManga::default()
        })
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn parse_instant(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

pub struct MangaCloud {
    info: SourceInfo,
    net: Net,
    page_tokens: Mutex<HashMap<Option<String>, Option<String>>>,
}

impl MangaCloud {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaCloud".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaCloud ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            page_tokens: Mutex::new(HashMap::new()),
        }
    }

    fn documents_root() -> String {
        format!(
            "https://firestore.googleapis.com/v1/projects/{PROJECT_ID}/databases/(default)/documents"
        )
    }

    fn document_url(path: &str, mask: &[&str]) -> String {
        let mut url = format!("{}/{path}?key={API_KEY}", Self::documents_root());
        for field in mask {
            let _formatted = write!(url, "&mask.fieldPaths={}", query_encode(field));
        }
        url
    }

    fn list_url(
        path: &str,
        page_size: i32,
        page_token: Option<&str>,
        order_by: Option<&str>,
        mask: &[&str],
    ) -> String {
        let mut url = Self::document_url(path, mask);
        let _formatted = write!(url, "&pageSize={page_size}");
        if let Some(token) = page_token {
            let _formatted = write!(url, "&pageToken={}", query_encode(token));
        }
        if let Some(order) = order_by {
            let _formatted = write!(url, "&orderBy={}", query_encode(order));
        }
        url
    }

    async fn get_bytes(&self, url: &str) -> Result<Vec<u8>, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        if response.code < 200 || response.code >= 300 {
            if serde_json::from_slice::<Value>(&response.body)
                .ok()
                .and_then(|value| value.get("error").cloned())
                .is_some()
            {
                return Err(SourceError::Io {
                    host_unreachable: false,
                });
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        Ok(response.body)
    }

    async fn get_document(&self, path: &str, mask: &[&str]) -> Result<Document, SourceError> {
        let bytes = self.get_bytes(&Self::document_url(path, mask)).await?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        firestore::to_document(&value)
            .ok_or_else(|| SourceError::Other("invalid document".to_owned()))
    }

    async fn list_documents(
        &self,
        path: &str,
        page_size: i32,
        page_token: Option<&str>,
        order_by: Option<&str>,
        mask: &[&str],
    ) -> Result<FirestorePage, SourceError> {
        let url = Self::list_url(path, page_size, page_token, order_by, mask);
        let bytes = self.get_bytes(&url).await?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let documents = value
            .get("documents")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |entries| {
                entries.iter().filter_map(firestore::to_document).collect()
            });
        let next_page_token = value
            .get("nextPageToken")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(FirestorePage {
            documents,
            next_page_token,
        })
    }

    async fn list_all_documents(
        &self,
        path: &str,
        page_size: i32,
        order_by: Option<&str>,
        mask: &[&str],
    ) -> Result<Vec<Document>, SourceError> {
        let mut documents = Vec::new();
        let mut page_token = None;
        loop {
            let page = self
                .list_documents(path, page_size, page_token.as_deref(), order_by, mask)
                .await?;
            documents.extend(page.documents);
            match page.next_page_token {
                Some(token) => page_token = Some(token),
                None => break,
            }
        }
        Ok(documents)
    }

    fn manga_from_document(document: &Document) -> Result<Option<SManga>, SourceError> {
        let manga: Manga = serde_json::from_value(Value::Object(document.fields.clone()))
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(manga.to_smanga(document.id()))
    }

    fn cached_token(&self, order: Option<&str>) -> Option<String> {
        self.page_tokens
            .lock()
            .ok()
            .and_then(|guard| guard.get(&order.map(str::to_owned)).cloned().flatten())
    }

    fn store_token(&self, order: Option<&str>, token: Option<String>) {
        if let Ok(mut guard) = self.page_tokens.lock() {
            guard.insert(order.map(str::to_owned), token);
        }
    }

    async fn page_token(
        &self,
        order: Option<&str>,
        page: i32,
    ) -> Result<Option<String>, SourceError> {
        if page <= 1 {
            return Ok(None);
        }
        if let Some(token) = self.cached_token(order) {
            return Ok(Some(token));
        }
        let mut token = None;
        for _ in 1..page {
            let result = self
                .list_documents(COLLECTION, PAGE_SIZE, token.as_deref(), order, &[])
                .await?;
            token = result.next_page_token;
            if token.is_none() {
                break;
            }
        }
        Ok(token)
    }

    async fn manga_page(&self, page: i32, order: Option<&str>) -> Result<MangasPage, SourceError> {
        let token = self.page_token(order, page).await?;
        let result = self
            .list_documents(COLLECTION, PAGE_SIZE, token.as_deref(), order, &[])
            .await?;
        self.store_token(order, result.next_page_token.clone());
        let mut mangas = Vec::new();
        for document in &result.documents {
            if let Some(manga) = Self::manga_from_document(document)? {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: result.next_page_token.is_some(),
        })
    }

    async fn get_manga(&self, id: &str) -> Result<Option<SManga>, SourceError> {
        let document = self
            .get_document(&format!("{COLLECTION}/{id}"), &[])
            .await?;
        Self::manga_from_document(&document)
    }

    async fn get_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let documents = self
            .list_all_documents(
                &format!("{COLLECTION}/{manga_id}/chapters"),
                CHAPTER_PAGE_SIZE,
                Some("index desc"),
                &["chapterNumber", "updatedAt"],
            )
            .await?;
        let mut chapters = Vec::new();
        for document in documents {
            let chapter: Chapter = serde_json::from_value(Value::Object(document.fields.clone()))
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            chapters.push(SChapter {
                url: format!("{manga_id}/chapters/{}", document.id()),
                name: format!("الفصل {}", document.id()),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32"
                )]
                chapter_number: chapter.chapter_number.map_or(-1.0, |v| v as f32),
                number: chapter
                    .chapter_number
                    .map(ext_common::metadata::chapter_number_string),
                date_upload: chapter.updated_at.as_deref().map_or(0, parse_instant),
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }

    async fn manga_by_url(&self, url: &url::Url) -> Result<Option<SManga>, SourceError> {
        let host = url::Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if host.as_deref() != url.host_str() {
            return Ok(None);
        }
        let segments: Vec<String> = url
            .path_segments()
            .map_or_default(|segments| segments.map(str::to_owned).collect());
        if segments.first().map(String::as_str) != Some("manga") {
            return Ok(None);
        }
        let Some(id) = segments.get(1).filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        self.get_manga(id).await
    }

    fn site_url(path: &str) -> String {
        format!("{BASE_URL}/manga/{path}")
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for MangaCloud {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "ترتيب حسب".to_owned(),
                values: SORT_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "الحالة".to_owned(),
                values: STATUS_NAMES.iter().map(|name| (*name).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.manga_page(page, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_page(page, Some("updatedAt desc")).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = url::Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas: Vec<SManga> = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut sort = 0;
        let mut status = 0;
        for change in filters {
            let state = usize::try_from(change.select_state.unwrap_or_default()).unwrap_or(0);
            match change.position {
                0 => sort = state.min(SORT_ORDERS.len() - 1),
                1 => status = state.min(STATUS_VALUES.len() - 1),
                _ => {}
            }
        }
        let order = *SORT_ORDERS
            .get(sort)
            .ok_or_else(|| SourceError::Other("invalid SORT_ORDERS index".to_owned()))?;
        let status = *STATUS_VALUES
            .get(status)
            .ok_or_else(|| SourceError::Other("invalid STATUS_VALUES index".to_owned()))?;
        let documents = self
            .list_all_documents(COLLECTION, SEARCH_PAGE_SIZE, order, &[])
            .await?;
        let mut mangas = Vec::new();
        for document in documents {
            let manga: Manga = serde_json::from_value(Value::Object(document.fields.clone()))
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            let status_matches = status.is_none_or(|value| manga.status.as_deref() == Some(value));
            if (query.trim().is_empty() || manga.matches(query.trim()))
                && status_matches
                && let Some(manga) = manga.to_smanga(document.id())
            {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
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
            self.get_manga(&manga.url)
                .await?
                .unwrap_or_else(|| manga.clone())
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.get_chapters(&manga.url).await?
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
        Ok((
            manga.map(|manga| Self::site_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| {
                    Some(Self::site_url(
                        chapter
                            .url
                            .rsplit_once('/')
                            .map_or(chapter.url.as_str(), |(parent, _)| parent),
                    ))
                })
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let document = self
            .get_document(&format!("{COLLECTION}/{}", chapter.url), &["pages"])
            .await?;
        let pages: Pages = serde_json::from_value(Value::Object(document.fields))
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(pages
            .pages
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn builds_firestore_urls_in_request_order() {
        assert_eq!(
            MangaCloud::list_url(
                "cloudmangas",
                300,
                None,
                Some("updatedAt desc"),
                &["genres"]
            ),
            "https://firestore.googleapis.com/v1/projects/ninja-brew-crew-4d79c/databases/(default)/documents/cloudmangas?key=AIzaSyAvdmgz_r_d89Eo8JBs9vAjUAJR451bMYU&mask.fieldPaths=genres&pageSize=300&orderBy=updatedAt%20desc"
        );
        assert_eq!(
            MangaCloud::list_url(
                "cloudmangas/abc/chapters",
                1000,
                None,
                Some("index desc"),
                &["chapterNumber", "updatedAt"]
            ),
            "https://firestore.googleapis.com/v1/projects/ninja-brew-crew-4d79c/databases/(default)/documents/cloudmangas/abc/chapters?key=AIzaSyAvdmgz_r_d89Eo8JBs9vAjUAJR451bMYU&mask.fieldPaths=chapterNumber&mask.fieldPaths=updatedAt&pageSize=1000&orderBy=index%20desc"
        );
    }

    #[test]
    fn builds_site_urls() {
        assert_eq!(
            MangaCloud::site_url("0123"),
            "https://mangacloud.online/manga/0123"
        );
        assert_eq!(
            MangaCloud::site_url("0123/chapters"),
            "https://mangacloud.online/manga/0123/chapters"
        );
    }
}
