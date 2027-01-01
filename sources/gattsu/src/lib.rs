mod date;
mod html;
mod parse;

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

use crate::html::{doc_base_url, strip_domain};
use crate::parse::{parse_chapters, parse_details, parse_manga_list, parse_pages};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const ACCEPT_LANGUAGE: &str = "pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7,es;q=0.6,gl;q=0.5";

pub struct Gattsu {
    config: Site,
    info: SourceInfo,
    net: Net,
}

impl Gattsu {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: false,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self { config, info, net }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn popular_url(&self, page: i32) -> String {
        if page == 1 {
            format!("{}/", self.config.base_url)
        } else {
            format!("{}/page/{page}", self.config.base_url)
        }
    }

    fn search_url(&self, query: &str, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/page/{page}/", self.config.base_url))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("s", query)
            .append_pair("post_type", "post");
        Ok(url)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn get_request(url: impl Into<String>) -> Request {
        Request::get(url).header("Accept-Language", ACCEPT_LANGUAGE)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Self::get_request(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response.url))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        if url
            .path_segments()
            .is_none_or(|mut segments| segments.all(str::is_empty))
        {
            return Ok(None);
        }
        let (doc, _, _) = self.get_doc(url.to_string()).await?;
        let mut details = parse_details(&doc, &self.config)?;
        details.url = strip_domain(url.as_str());
        Ok(Some(details))
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, _, response_url) = self.get_doc(self.manga_url(manga)).await?;
        let mut details = parse_details(&doc, &self.config)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = parse_chapters(&doc, &response_url, &self.config)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Gattsu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _, _) = self.get_doc(self.popular_url(page)).await?;
        parse_manga_list(&doc, &self.config)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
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
        let url = self.search_url(query, page)?;
        let (doc, _, _) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &self.config)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base, response_url) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base, &response_url, &self.config)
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
        let mut request = Self::get_request(url);
        if !page.url.is_empty() {
            request = request.header("Referer", &page.url);
        }
        let fetched = self.net.send(request).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::get_request(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_match_the_theme() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Gattsu::new(
            sites::site("hentaitokyo").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(source.popular_url(1), "https://hentaitokyo.net/");
        assert_eq!(source.popular_url(2), "https://hentaitokyo.net/page/2");
        assert_eq!(
            source.search_url("love", 1)?.as_str(),
            "https://hentaitokyo.net/page/1/?s=love&post_type=post"
        );
        assert_eq!(
            source.search_url("a b", 2)?.as_str(),
            "https://hentaitokyo.net/page/2/?s=a+b&post_type=post"
        );
        Ok(())
    }

    #[tokio::test]
    async fn latest_is_unsupported() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Gattsu::new(sites::site("hentaitokyo").unwrap(), net, clock);
        assert!(matches!(
            source.latest(1).await,
            Err(SourceError::Unsupported)
        ));
    }
}
