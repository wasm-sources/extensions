mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{document_base, parse_catalogue, parse_chapters, parse_details, parse_pages};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dassouscan.com";
const PREF_HIDE_PREMIUM: &str = "pref_hide_premium";

pub struct Dassouscan {
    info: SourceInfo,
    net: Net,
    hide_premium: Mutex<bool>,
}

impl Dassouscan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_036_720_639_283_559_699,
                name: "Dassou Scan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Dassou Scan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_premium: Mutex::new(true),
        }
    }

    fn hides_premium(&self) -> bool {
        self.hide_premium.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_PREMIUM.to_owned()),
            title: Some("Masquer les chapitres premium".to_owned()),
            summary: Some("Masquer les chapitres verrouillés en accès anticipé payant".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hides_premium()),
            default: true,
        }]
    }

    fn catalogue_url(key: &str, value: &str, page: i32) -> String {
        let Ok(mut url) = Url::parse(&format!("{BASE_URL}/catalogue")) else {
            return format!("{BASE_URL}/catalogue");
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair(key, value);
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        url.into()
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Ok(base) = Url::parse(BASE_URL) else {
            return Ok(None);
        };
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first() != Some(&"manga") || segments.len() != 2 {
            return Ok(None);
        }
        let (doc, base, response) = self.get_document(url.to_string()).await?;
        Ok(Some(parse_details(&doc, &base, &response.url)?))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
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

fn is_web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Dassouscan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.hide_premium.lock()
        {
            *guard = enabled;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self
            .get_document(Self::catalogue_url("tri", "popular", page))
            .await?;
        parse_catalogue(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self
            .get_document(Self::catalogue_url("tri", "latest", page))
            .await?;
        parse_catalogue(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = is_web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let (doc, base, _) = self
            .get_document(Self::catalogue_url("q", query, page))
            .await?;
        parse_catalogue(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, response) = self.get_document(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base, &response.url)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base, self.hides_premium())?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        parse_pages(&doc, &base)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
