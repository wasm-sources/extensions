mod dto;
mod filters;
mod image;
mod proto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Reverse;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use md5::{Digest, Md5};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{SearchParameter, SeriesEntry};
use crate::proto::Message;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangamillion.shueisha.co.jp";
const API_URL: &str = "https://api.mangamillion.shueisha.co.jp/api";
const SERVICE_LANGUAGES: [&str; 14] = [
    "de", "en", "es", "fr", "hi", "id", "it", "ja", "ko-KR", "pt-BR", "ru", "th", "vi", "zh-CN",
];
const ACCEPT_LANGUAGE: &str = "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7";
const FORBIDDEN: u16 = 403;

pub struct Mangamillion {
    info: SourceInfo,
    net: Net,
    service_lang: String,
    token: Mutex<Option<String>>,
    parameters: Mutex<Option<SearchParameter>>,
}

fn api_url(path: &str, pairs: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{API_URL}/{path}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    if !pairs.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
    }
    Ok(url)
}

fn api_request(url: &Url, token: &str) -> Request {
    Request::get(url.as_str())
        .header("Access-Token", token)
        .header("Accept-Language", ACCEPT_LANGUAGE)
}

fn join_ids(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
}

fn source_id(lang: &str) -> i64 {
    let digest = Md5::digest(format!("manga million/{lang}/1").as_bytes());
    let mut bytes = [0; 8];
    for (dest, byte) in bytes.iter_mut().zip(digest) {
        *dest = byte;
    }
    i64::from_be_bytes(bytes) & i64::MAX
}

impl Mangamillion {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let service_lang = if SERVICE_LANGUAGES.contains(&lang) {
            lang
        } else {
            "en"
        };
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "Manga Million".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Million ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            service_lang: service_lang.to_owned(),
            token: Mutex::new(None),
            parameters: Mutex::new(None),
        }
    }

    fn base_pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("service_language", self.service_lang.clone()),
            ("avif_enable", "true".to_owned()),
        ]
    }

    fn stored_token(&self) -> String {
        self.token
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn store_token(&self, token: &str) {
        if let Ok(mut guard) = self.token.lock() {
            *guard = Some(token.to_owned());
        }
    }

    fn cached_parameters(&self) -> Option<SearchParameter> {
        self.parameters.lock().ok().and_then(|guard| guard.clone())
    }

    async fn token_for(&self, rejected: &str) -> Result<String, SourceError> {
        let current = self.stored_token();
        if !current.is_empty() && current != rejected {
            return Ok(current);
        }
        let url = api_url(
            "register",
            &[("service_language", self.service_lang.clone())],
        )?;
        let request =
            Request::post(url.as_str(), Vec::new()).header("Accept-Language", ACCEPT_LANGUAGE);
        let body = self.net.send(request).await?.success()?.body;
        let token = dto::access_token(&Message::parse(&body)?)?;
        self.store_token(&token);
        Ok(token)
    }

    async fn get_api(&self, path: &str, extra: &[(&str, String)]) -> Result<Vec<u8>, SourceError> {
        let mut pairs = self.base_pairs();
        pairs.extend(extra.iter().map(|(key, value)| (*key, value.clone())));
        let url = api_url(path, &pairs)?;
        let used = self.stored_token();
        if !used.is_empty() {
            let response: Response = self.net.send(api_request(&url, &used)).await?;
            if response.code != FORBIDDEN {
                return Ok(response.success()?.body);
            }
        }
        let token = self.token_for(&used).await?;
        Ok(self
            .net
            .send(api_request(&url, &token))
            .await?
            .success()?
            .body)
    }

    async fn load_parameters(&self) -> Result<(), SourceError> {
        let body = self.get_api("search_parameter", &[]).await?;
        if let Some(parameters) = dto::search_parameters(&Message::parse(&body)?)?
            && let Ok(mut guard) = self.parameters.lock()
        {
            *guard = Some(parameters);
        }
        Ok(())
    }

    async fn manga_list(
        &self,
        key: fn(&SeriesEntry) -> Option<i64>,
    ) -> Result<MangasPage, SourceError> {
        let body = self.get_api("manga_list", &[]).await?;
        let root = Message::parse(&body)?;
        let mut entries: Vec<SeriesEntry> = dto::series_entries(&root, 22)?
            .into_iter()
            .filter(|entry| entry.languages.contains(&self.info.lang))
            .collect();
        entries.sort_by_key(|entry| Reverse(key(entry)));
        Ok(MangasPage {
            mangas: entries.iter().map(SeriesEntry::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn details(&self, title_id: &str) -> Result<SManga, SourceError> {
        let body = self
            .get_api(
                "title_detail",
                &[("original_title_id", title_id.to_owned())],
            )
            .await?;
        let mut manga = dto::details(&Message::parse(&body)?)?;
        manga.initialized = true;
        Ok(manga)
    }

    async fn chapter_list(&self, title_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let body = self
            .get_api(
                "chapter_list",
                &[
                    ("original_title_id", title_id.to_owned()),
                    ("translated_language", self.info.lang.clone()),
                ],
            )
            .await?;
        dto::chapters(&Message::parse(&body)?, title_id)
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
impl Source for Mangamillion {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(parameters) = self.cached_parameters() {
            return Ok(filters::build(&parameters));
        }
        let _preload = self.load_parameters().await;
        Ok(vec![Filter::Header {
            name: filters::FILTER_HINT.to_owned(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(|entry| entry.views).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(|entry| entry.upload_time).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (tag_ids, rating_ids) = self.cached_parameters().map_or_else(
            || (Vec::new(), Vec::new()),
            |parameters| filters::checked_ids(&filters::groups(&parameters), filters),
        );
        let mut extra = vec![("translated_language", self.info.lang.clone())];
        if !query.trim().is_empty() {
            extra.push(("text", query.to_owned()));
        }
        if !tag_ids.is_empty() {
            extra.push(("tag_id", join_ids(&tag_ids)));
        }
        if !rating_ids.is_empty() {
            extra.push(("rating_id", join_ids(&rating_ids)));
        }
        let body = self.get_api("search", &extra).await?;
        let entries = dto::series_entries(&Message::parse(&body)?, 20)?;
        Ok(MangasPage {
            mangas: entries
                .iter()
                .filter(|entry| entry.languages.contains(&self.info.lang))
                .map(SeriesEntry::to_smanga)
                .collect(),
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
        let title_id = manga.url.clone();
        let manga = if fetch_details {
            self.details(&title_id).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&title_id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url =
            manga.map(|manga| format!("{BASE_URL}/{}/title/{}", self.service_lang, manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let title_id = chapter
                .memo
                .get("titleId")
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other("chapter without a title id".to_owned()))?;
            chapter_urls.push(Some(format!(
                "{BASE_URL}/{}/title/{title_id}/chapter/{}",
                self.service_lang, chapter.url
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self
            .get_api(
                "viewer",
                &[
                    ("translated_chapter_id", chapter.url.clone()),
                    ("quality", "middle".to_owned()),
                ],
            )
            .await?;
        dto::pages(&Message::parse(&body)?)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let (request_url, cipher) = image::split_fragment(&url);
        let mut response = self.net.send(Request::get(request_url)).await?.success()?;
        if let Some(cipher) = cipher {
            response.body = image::decrypt(&response.body, &cipher)?;
        }
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(response.into_fetched())
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::source_id;

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("en"), 5_427_621_842_719_614_942);
        assert_eq!(source_id("zh-TW"), 5_892_305_961_700_928_875);
    }
}
