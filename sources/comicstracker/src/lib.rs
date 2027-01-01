mod dto;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{EditionListDto, EditionPageDto, HomeDto, SearchDto};
use crate::nextjs::has_fields;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_468_849_851_372_889_790;
const BASE_URL: &str = "https://comics-tracker.net";
const IMAGES_URL: &str = "https://images.comics-tracker.net";

pub struct ComicsTracker {
    info: SourceInfo,
    net: Net,
    now: Clock,
    signature: Mutex<Option<(String, String)>>,
}

impl ComicsTracker {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Comics Tracker".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Comics Tracker ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            signature: Mutex::new(None),
        }
    }

    async fn get_text(&self, url: String) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn next_js_value(
        &self,
        url: String,
        keys: &'static [&'static str],
    ) -> Result<serde_json::Value, SourceError> {
        let html = self.get_text(url).await?;
        nextjs::extract_next_js(&html, &has_fields(keys))?
            .ok_or_else(|| SourceError::Other("Next.js data not found".to_owned()))
    }

    fn list_url(folder: &str) -> String {
        let prefix = URL_SAFE_NO_PAD.encode(folder.as_bytes());
        format!("{BASE_URL}/api/r2-proxy/list?prefix64={prefix}")
    }

    fn signature_query(&self, query: &str) -> Option<String> {
        self.signature
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .filter(|(_, cached)| cached == query)
            .map(|(_, cached)| cached)
    }

    async fn fetch_signature(&self, folder: &str) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::list_url(folder)))
            .await?
            .success()?;
        let query = response
            .header("x-pages-query")
            .ok_or_else(|| SourceError::Other("missing x-pages-query".to_owned()))?
            .to_owned();
        if let Ok(mut guard) = self.signature.lock() {
            *guard = Some((folder.to_owned(), query.clone()));
        }
        Ok(query)
    }

    fn is_signed(&self, query: &str) -> bool {
        let Some(expiry) = query_parameter(query, "e") else {
            return false;
        };
        let Ok(expiry) = expiry.parse::<i64>() else {
            return false;
        };
        expiry.saturating_mul(1000) > (self.now)().saturating_add(60_000)
    }

    async fn signed_image_url(&self, page: &Page) -> Result<String, SourceError> {
        let image_url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
        let parsed = Url::parse(&image_url)
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
        let query = parsed.query().unwrap_or_default();
        if self.is_signed(query) {
            return Ok(image_url);
        }
        let folder = parsed
            .query_pairs()
            .find(|(key, _)| key == "p")
            .map_or_else(String::new, |(_, value)| value.into_owned());
        let signature = if let Some(cached) = self.signature_query(&folder)
            && self.is_signed(&cached)
        {
            cached
        } else {
            self.fetch_signature(&folder).await?
        };
        let base = image_url.split('?').next().unwrap_or(&image_url);
        Ok(format!("{base}?{signature}"))
    }
}

fn query_parameter<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .find_map(|pair| pair.split_once('=').filter(|(key, _)| *key == name))
        .map(|(_, value)| value)
}

#[async_trait]
impl Source for ComicsTracker {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let value = self
            .next_js_value(format!("{BASE_URL}/"), &["topEngagement"])
            .await?;
        let home: HomeDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: home
                .top_engagement
                .into_iter()
                .map(|card| card.into_manga(BASE_URL))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let value = self
            .next_js_value(format!("{BASE_URL}/recent"), &["editions"])
            .await?;
        let recent: EditionListDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: recent
                .editions
                .into_iter()
                .map(|card| card.into_manga(BASE_URL))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.latest(page).await;
        }
        let url = format!(
            "{BASE_URL}/api/search?q={}&scope=vf&page={}&limit=60",
            encode_query(query.trim()),
            page - 1
        );
        let result: SearchDto = serde_json::from_str(&self.get_text(url).await?)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: result
                .items
                .into_iter()
                .map(|card| card.into_manga(BASE_URL))
                .collect(),
            has_next_page: result.has_more,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let value = self.next_js_value(url, &["edition", "breadcrumbs"]).await?;
        let edition: EditionPageDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter = edition.to_chapter(manga.url.clone());
        Ok(MangaUpdate {
            manga: edition.into_manga(BASE_URL, manga.url),
            chapters: vec![chapter],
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
        let folder = chapter
            .memo
            .get("folder")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("missing folder".to_owned()))?;
        let response = self
            .net
            .send(Request::get(Self::list_url(folder)))
            .await?
            .success()?;
        let signature = response
            .header("x-pages-query")
            .ok_or_else(|| SourceError::Other("missing x-pages-query".to_owned()))?
            .to_owned();
        let keys: Vec<String> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(keys
            .into_iter()
            .filter(|key| is_image(key))
            .enumerate()
            .map(|(index, key)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{IMAGES_URL}/{}?{signature}", encode_path(&key))),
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
        let url = self.signed_image_url(page).await?;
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

fn is_image(key: &str) -> bool {
    let key = key.to_lowercase();
    [".jpg", ".jpeg", ".png", ".webp"]
        .iter()
        .any(|extension| key.ends_with(extension))
}

fn encode_path(path: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(path.len());
    for byte in path.as_bytes() {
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
            | b'&'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b'+'
            | b','
            | b';'
            | b'='
            | b':'
            | b'@'
            | b'/' => out.push(char::from(*byte)),
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(value.len());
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
    fn paths_keep_slashes_and_encode_spaces() {
        assert_eq!(
            encode_path("a/Books of Doom/1.jpg"),
            "a/Books%20of%20Doom/1.jpg"
        );
    }

    #[test]
    fn only_image_keys_are_kept() {
        assert!(is_image("a/001.JPEG"));
        assert!(is_image("a/001.webp"));
        assert!(!is_image("a/001.txt"));
    }

    #[test]
    fn signatures_expire_after_their_epoch() {
        let source = ComicsTracker::new("fr", Net::Tape("unused".into()), Arc::new(|| 1_000_000));
        assert!(source.is_signed("e=2000&s=x"));
        assert!(!source.is_signed("e=1000&s=x"));
    }

    #[test]
    fn prefixes_are_url_safe_base64() {
        assert_eq!(
            ComicsTracker::list_url("a b/"),
            "https://comics-tracker.net/api/r2-proxy/list?prefix64=YSBiLw"
        );
    }
}
