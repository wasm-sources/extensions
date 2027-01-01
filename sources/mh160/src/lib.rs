mod filters;
mod html;
mod pages;
mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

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

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mh160mh.com";
const MOBILE_URL: &str = "https://m.mh160mh.com";
const SOURCE_ID: i64 = 8_202_483_679_232_242_177;
const HOT_RANKING: &str = "zaixian_hit.html";
const RECENT_RANKING: &str = "zaixian_recent.html";

pub struct Mh160 {
    info: SourceInfo,
    net: Net,
}

impl Mh160 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "漫画160".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("漫画160 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_text(&self, url: &str) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(String::from_utf8_lossy(&response.body).into_owned())
    }

    async fn fetch_html(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let body = self.fetch_text(url).await?;
        Ok((Html::parse_document(&body), page_base(url)?))
    }

    async fn mobile_ranking(&self, ranking: &str) -> Result<MangasPage, SourceError> {
        let url = format!("{MOBILE_URL}/kanmanhua/{ranking}");
        let (html, base) = self.fetch_html(&url).await?;
        Ok(MangasPage {
            mangas: parse::mobile_list(&html, &base)?,
            has_next_page: false,
        })
    }

    async fn search_keyword(&self, key: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = search_url(key, page)?;
        let (html, base) = self.fetch_html(url.as_str()).await?;
        Ok(MangasPage {
            mangas: parse::search_list(&html, &base)?,
            has_next_page: false,
        })
    }

    async fn browse_category(&self, slug: Option<&str>) -> Result<MangasPage, SourceError> {
        let path = slug.unwrap_or(HOT_RANKING);
        let url = format!("{MOBILE_URL}/kanmanhua/{path}");
        let (html, base) = self.fetch_html(&url).await?;
        Ok(MangasPage {
            mangas: parse::category_list(&html, &base)?,
            has_next_page: false,
        })
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if base_host.as_deref() != url.host_str() {
            return Ok(None);
        }
        let pattern = Regex::new(r"^/kanmanhua/([A-Za-z0-9]+)/?")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(captures) = pattern.captures(url.path()) else {
            return Ok(None);
        };
        let manga_url = format!(
            "/kanmanhua/{}/",
            captures.get(1).map_or("", |id| id.as_str())
        );
        let (html, base) = self.fetch_html(&format!("{BASE_URL}{manga_url}")).await?;
        let mut details = parse::details(&html, &base)?;
        details.url = manga_url;
        Ok(Some(details))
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

fn page_base(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

fn search_url(key: &str, page: i32) -> Result<Url, SourceError> {
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
        segments.extend(["statics", "searchelxt1e1.aspx"]);
    }
    url.query_pairs_mut()
        .append_pair("key", key)
        .append_pair("page", &page.to_string());
    if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
        url.set_query(Some(&encoded));
    }
    Ok(url)
}

#[async_trait]
impl Source for Mh160 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.mobile_ranking(HOT_RANKING).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.mobile_ranking(RECENT_RANKING).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let key = query.trim();
        if key.is_empty() {
            self.browse_category(filters::selected_slug(filters)).await
        } else {
            self.search_keyword(key, page).await
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (html, base) = self.fetch_html(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse::details(&html, &base)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse::chapters(&html, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self
            .fetch_text(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        pages::page_list(&body, BASE_URL)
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
