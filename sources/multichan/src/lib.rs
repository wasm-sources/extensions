mod filters;
mod html;
mod parse;
mod preferences;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::preferences::Settings;
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const POPULAR_LABELS: &[&str] = &["Вперед"];
const SEARCH_LABELS: &[&str] = &["Далее", "Вперед"];

pub struct MultiChan {
    config: Site,
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl MultiChan {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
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
        let settings = Settings::new(&config);
        Self {
            config,
            info,
            net,
            settings,
        }
    }

    fn base(&self) -> String {
        self.settings.base_url()
    }

    fn site_host(&self) -> Option<String> {
        Url::parse(&self.base())
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned))
    }

    fn is_site_host(&self, host: &str) -> bool {
        self.site_host().is_some_and(|base| base == host)
            || self
                .config
                .extra_hosts
                .iter()
                .any(|domain| host == domain || host.ends_with(&format!(".{domain}")))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn list(&self, url: String, next_labels: &[&str]) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        Ok(MangasPage {
            mangas: parse::cards(&doc, &base)?,
            has_next_page: parse::has_link_containing(&doc, next_labels)?,
        })
    }

    async fn manga_page(&self, url: String) -> Result<(SManga, Vec<SChapter>), SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        Ok((
            parse::manga_details(&doc, &base)?,
            parse::chapters(&doc, &base)?,
        ))
    }

    async fn manga_from_url(&self, query: &str) -> Result<Option<SManga>, SourceError> {
        let Some(url) = absolute_url(query) else {
            return Ok(None);
        };
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let is_manga = url.host_str().is_some_and(|host| self.is_site_host(host))
            && matches!(segments.as_slice(), ["manga", slug] if slug.strip_suffix(".html").is_some());
        if !is_manga {
            return Ok(None);
        }
        let path = url.path().to_owned();
        let (mut manga, _) = self.manga_page(url.to_string()).await?;
        manga.url = path;
        Ok(Some(manga))
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<String, SourceError> {
        let base = self.base();
        if query.is_empty() {
            return Ok(filters::listing_path(&base, page, &filters::query(changes)));
        }
        let mut url = Url::parse(&base).map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("do", "search")
            .append_pair("subaction", "search")
            .append_pair("story", query)
            .append_pair("search_start", &page.to_string());
        Ok(url.to_string())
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

fn offset(page: i32) -> i32 {
    20 * (page - 1)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for MultiChan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/mostfavorites?offset={}", self.base(), offset(page));
        self.list(url, POPULAR_LABELS).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/manga/new?offset={}", self.base(), offset(page));
        self.list(url, POPULAR_LABELS).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(manga) = self.manga_from_url(query).await? {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let url = self.search_url(page, query, filters)?;
        self.list(url, SEARCH_LABELS).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.base(), manga.url);
        let (details, chapters) = self.manga_page(url).await?;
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
        let base = self.base();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.base(), chapter.url);
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        parse::pages(&body)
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }
}
