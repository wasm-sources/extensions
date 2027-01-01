mod dto;
mod filters;
mod html;
mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Manga, MangaUrl, Term, memo_id};
use crate::filters::{Query, filter_list, multipart};
use crate::html::{doc_base_url, parse_selector};
use crate::parse::{chapter_items, has_next_page, pages, search_slugs};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct NatsuId {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    nonce: Mutex<Option<String>>,
    genres: Mutex<Option<Vec<Term>>>,
}

impl NatsuId {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.custom_base_url,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            nonce: Mutex::new(None),
            genres: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn api_url(&self, path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{}{path}", self.config.base_url))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn cached_genres(&self) -> Option<Vec<Term>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn cached_nonce(&self) -> Option<String> {
        self.nonce.lock().ok().and_then(|guard| guard.clone())
    }

    fn chapter_page(&self) -> String {
        if self.config.quirks.contains(&Quirk::ChapterListFirstPage) {
            return "1".to_owned();
        }
        let cache_buster = 99 + (self.now)().rem_euclid(9_900);
        cache_buster.to_string()
    }

    fn manga_url(&self, manga: &SManga) -> Result<String, SourceError> {
        let slug = manga_slug(manga, &self.config.base_url)?;
        Ok(format!("{}/manga/{slug}/", self.config.base_url))
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_mangas(&self, url: Url) -> Result<Vec<Manga>, SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("manga json: {error}")))
    }

    async fn nonce(&self) -> Result<String, SourceError> {
        if let Some(nonce) = self.cached_nonce() {
            return Ok(nonce);
        }
        let url = format!(
            "{}/wp-admin/admin-ajax.php?type=search_form&action=get_nonce",
            self.config.base_url
        );
        let (doc, _) = self.get_doc(url).await?;
        let sel = parse_selector("input[name=search_nonce]")?;
        let nonce = doc
            .select(&sel)
            .next()
            .and_then(|input| input.attr("value"))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("Unable to get nonce".to_owned()))?;
        if let Ok(mut guard) = self.nonce.lock() {
            *guard = Some(nonce.clone());
        }
        Ok(nonce)
    }

    async fn advanced_search(&self, page: i32, query: &Query) -> Result<MangasPage, SourceError> {
        let nonce = self.nonce().await?;
        let (content_type, body) = multipart(&query.form_parts(&nonce, page));
        let url = format!(
            "{}/wp-admin/admin-ajax.php?action=advanced_search",
            self.config.base_url
        );
        let response = self
            .net
            .send(Request::post(url, body).header("Content-Type", content_type))
            .await?
            .success()?;
        let base = self.base()?;
        let (slugs, has_next) = {
            let doc = Html::parse_fragment(&response.text());
            (search_slugs(&doc, &base)?, has_next_page(&doc)?)
        };
        if slugs.is_empty() {
            return Ok(MangasPage::default());
        }
        let mangas = self.slug_mangas(&slugs).await?;
        Ok(MangasPage {
            mangas,
            has_next_page: has_next,
        })
    }

    async fn slug_mangas(&self, slugs: &[String]) -> Result<Vec<SManga>, SourceError> {
        let mut url = self.api_url("/wp-json/wp/v2/manga")?;
        {
            let mut pairs = url.query_pairs_mut();
            for slug in slugs {
                pairs.append_pair("slug[]", slug);
            }
            pairs.append_pair("per_page", &(slugs.len() + 1).to_string());
            pairs.append_key_only("_embed");
        }
        let mut by_slug: HashMap<String, Manga> = HashMap::new();
        for manga in self.get_mangas(url).await? {
            if !manga.is_novel() {
                by_slug.insert(manga.slug.clone(), manga);
            }
        }
        Ok(slugs
            .iter()
            .filter_map(|slug| by_slug.get(slug))
            .map(Manga::to_manga)
            .collect())
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(slug) = url.path_segments().and_then(|mut parts| parts.nth(1)) else {
            return Ok(None);
        };
        let mut api = self.api_url("/wp-json/wp/v2/manga")?;
        {
            let mut pairs = api.query_pairs_mut();
            pairs.append_pair("slug[]", slug);
            pairs.append_key_only("_embed");
        }
        let manga = self
            .get_mangas(api)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("no manga for slug".to_owned()))?;
        if manga.is_novel() {
            return Err(SourceError::Other("Novels are not supported".to_owned()));
        }
        Ok(Some(manga.to_manga()))
    }

    async fn manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let url = format!("{}/wp-json/wp/v2/manga/{id}?_embed", self.config.base_url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let manga: Manga = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("manga json: {error}")))?;
        Ok(manga.to_manga())
    }

    async fn chapter_list(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut url = self.api_url("/wp-admin/admin-ajax.php")?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("manga_id", id);
            pairs.append_pair("action", "chapter_list");
            pairs.append_pair("page", &self.chapter_page());
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let base = self.base()?;
        let doc = Html::parse_fragment(&response.text());
        chapter_items(&doc, &base)
    }

    async fn manga_id_from_page(&self, manga: &SManga) -> Result<String, SourceError> {
        let (doc, _) = self.get_doc(self.manga_url(manga)?).await?;
        let sel = parse_selector("#gallery-list")?;
        let hx_get = doc
            .select(&sel)
            .next()
            .and_then(|list| list.attr("hx-get"))
            .ok_or_else(|| SourceError::Other("missing gallery list".to_owned()))?;
        let after = hx_get
            .split_once("manga_id=")
            .map_or(hx_get, |(_, rest)| rest);
        Ok(after.split('&').next().unwrap_or_default().to_owned())
    }

    async fn genre_terms(&self) -> Result<Vec<Term>, SourceError> {
        let url = format!(
            "{}/wp-json/wp/v2/genre?per_page=100&page=1&orderby=count&order=desc",
            self.config.base_url
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("genre json: {error}")))
    }
}

fn manga_id(manga: &SManga) -> Result<Option<String>, SourceError> {
    if let Some(id) = memo_id(&manga.memo) {
        return Ok(Some(id));
    }
    if manga.url.starts_with('{') {
        let parsed: MangaUrl = serde_json::from_str(&manga.url)
            .map_err(|error| SourceError::Other(format!("manga url: {error}")))?;
        return Ok(Some(parsed.id.to_string()));
    }
    let Some(description) = manga.description.as_deref().map(str::trim) else {
        return Ok(None);
    };
    let regex = Regex::new(r"ID: (\d+)").map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(regex
        .captures(description)
        .and_then(|captures| captures.get(1))
        .map(|id| id.as_str().to_owned()))
}

fn manga_slug(manga: &SManga, base_url: &str) -> Result<String, SourceError> {
    if manga.url.starts_with('{') {
        let parsed: MangaUrl = serde_json::from_str(&manga.url)
            .map_err(|error| SourceError::Other(format!("manga url: {error}")))?;
        return Ok(parsed.slug);
    }
    let url = Url::parse(&format!("{base_url}{}", manga.url))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments()
        .and_then(|mut parts| parts.nth(1).map(str::to_owned))
        .ok_or_else(|| SourceError::Other("missing manga slug".to_owned()))
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for NatsuId {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.advanced_search(page, &Query::with_sort(0)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.advanced_search(page, &Query::with_sort(2)).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let terms = self.cached_genres().unwrap_or_default();
        let mut parsed = Query::from_changes(filters, &terms);
        parsed.text = query.trim().to_owned();
        self.advanced_search(page, &parsed).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(terms) = self.cached_genres() {
            return Ok(filter_list(Some(&terms)));
        }
        if let Ok(terms) = self.genre_terms().await
            && let Ok(mut guard) = self.genres.lock()
        {
            *guard = Some(terms);
        }
        Ok(filter_list(None))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = match manga_id(&manga)? {
            Some(id) => id,
            None => self.manga_id_from_page(&manga).await?,
        };
        let details = if fetch_details {
            self.manga_details(&id).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&id).await?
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
        let manga_url = match manga {
            Some(manga) => Some(self.manga_url(manga)?),
            None => None,
        };
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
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
        if !self.config.custom_base_url {
            return Ok(Vec::new());
        }
        let current = self.config.base_url.clone();
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.config.base_url.clone()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.preferences().await
    }
}
