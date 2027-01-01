mod crypto;
mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Manga, MangaList, Pages, PagesBox, Token};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kawaiimanga.org";
const API_URL: &str = "https://manga-api.kawaii-anime.com/api/manga";
const APP_KEY: &str = "km_2026_live";
const SOURCE_ID: i64 = 5_037_404_094_705_788_694;

pub struct KawiiManga {
    info: SourceInfo,
    net: Net,
    now: Clock,
    token: Mutex<Option<(String, i64)>>,
}

impl KawiiManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let display_name = format!("Kawii Manga ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kawii Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            token: Mutex::new(None),
        }
    }

    fn own_url(action: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(API_URL)
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.set_path("/api/manga/own");
        url.query_pairs_mut().append_pair("action", action);
        Ok(url)
    }

    fn token_url() -> Result<String, SourceError> {
        let mut url = Url::parse(API_URL)
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.set_path("/api/manga/token");
        Ok(url.into())
    }

    fn send(&self, url: &str, token: &str) -> impl Future<Output = Result<Response, SourceError>> {
        let request = Request::get(url)
            .header("x-app-key", APP_KEY)
            .header("x-app-token", token);
        let net = self.net.clone();
        async move { net.send(request).await }
    }

    fn cached_token(&self) -> Option<String> {
        let guard = self.token.lock().ok()?;
        let (token, expiry) = guard.as_ref()?;
        let result = (*expiry > (self.now)()).then(|| token.clone());
        drop(guard);
        result
    }

    async fn fetch_token(&self) -> Result<String, SourceError> {
        let url = Self::token_url()?;
        let response = self
            .net
            .send(Request::get(url).header("x-app-key", APP_KEY))
            .await?
            .success()?;
        let parsed: Token = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid token json: {error}")))?;
        let expiry = (self.now)().saturating_add((parsed.expires_in - 120).max(0) * 1000);
        if let Ok(mut guard) = self.token.lock() {
            *guard = Some((parsed.token.clone(), expiry));
        }
        Ok(parsed.token)
    }

    async fn auth_token(&self) -> Result<String, SourceError> {
        if let Some(token) = self.cached_token() {
            return Ok(token);
        }
        self.fetch_token().await
    }

    async fn api_get(&self, url: &str) -> Result<Response, SourceError> {
        let token = self.auth_token().await?;
        let response = self.send(url, &token).await?;
        if response.code != 401 {
            return response.success();
        }
        let token = self.fetch_token().await?;
        self.send(url, &token).await?.success()
    }

    async fn api_get_with_token(&self, url: &str) -> Result<(Response, String), SourceError> {
        let token = self.auth_token().await?;
        let response = self.send(url, &token).await?;
        if response.code != 401 {
            return Ok((response.success()?, token));
        }
        let token = self.fetch_token().await?;
        let response = self.send(url, &token).await?.success()?;
        Ok((response, token))
    }

    async fn browse(&self, page: i32, sort: Option<&str>) -> Result<MangasPage, SourceError> {
        let mut url = Self::own_url("browse")?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if let Some(sort) = sort {
                pairs.append_pair("sort", sort);
            }
        }
        let response = self.api_get(url.as_str()).await?;
        let parsed: MangaList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid browse json: {error}")))?;
        Ok(MangasPage {
            mangas: parsed.results.iter().map(Manga::to_smanga).collect(),
            has_next_page: parsed.has_more,
        })
    }

    async fn fetch_series(&self, slug: &str) -> Result<Manga, SourceError> {
        let mut url = Self::own_url("series")?;
        url.query_pairs_mut().append_pair("slug", slug);
        let response = self.api_get(url.as_str()).await?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))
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
impl Source for KawiiManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        self.browse(page, Some("views")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, None).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::own_url("search")?;
        url.query_pairs_mut().append_pair("q", query);
        let response = self.api_get(url.as_str()).await?;
        let parsed: MangaList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid search json: {error}")))?;
        Ok(MangasPage {
            mangas: parsed.results.iter().map(Manga::to_smanga).collect(),
            has_next_page: parsed.has_more,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let entry = self.fetch_series(&manga.url).await?;
        Ok(MangaUpdate {
            manga: entry.to_smanga(),
            chapters: entry.to_schapters(),
            related: None,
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
            .map(|chapter| Some(format!("{BASE_URL}/reader/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(chapter_id) = chapter.memo.get("id").and_then(serde_json::Value::as_str) else {
            return Ok(Vec::new());
        };
        let mut url = Self::own_url("pages")?;
        url.query_pairs_mut().append_pair("chapterId", chapter_id);
        let (response, token) = self.api_get_with_token(url.as_str()).await?;
        let parsed: PagesBox = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
        let plaintext = crypto::decrypt_box(&parsed.box_field.i, &parsed.box_field.d, &token)?;
        let pages: Pages = serde_json::from_str(&plaintext)
            .map_err(|error| SourceError::Other(format!("invalid pages box: {error}")))?;
        Ok(pages
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn browse_urls_carry_the_action_and_page() {
        let mut url = KawiiManga::own_url("browse").ok();
        if let Some(url) = url.as_mut() {
            url.query_pairs_mut().append_pair("page", "2");
            url.query_pairs_mut().append_pair("sort", "views");
        }
        assert_eq!(
            url.map(|url| url.to_string()).as_deref(),
            Some(
                "https://manga-api.kawaii-anime.com/api/manga/own?action=browse&page=2&sort=views"
            )
        );
    }

    #[test]
    fn token_urls_point_at_the_api() {
        assert_eq!(
            KawiiManga::token_url().ok().as_deref(),
            Some("https://manga-api.kawaii-anime.com/api/manga/token")
        );
    }

    #[test]
    fn short_tokens_keep_their_whole_text() {
        assert_eq!(crypto::sha256_key("a").len(), 32);
    }
}
