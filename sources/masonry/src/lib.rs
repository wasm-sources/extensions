mod filters;
mod html;
mod markdown;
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
use percent_encoding::percent_decode_str;
use scraper::Html;
use tokio::sync::{Mutex, mpsc::Sender};
use url::Url;

use crate::filters::{FilterCache, Tag, build_filters, grid_content, tag_changes};
use crate::html::{doc_base_url, parse_selector};
use crate::parse::{
    gallery_links, image_url, parse_details, parse_listing, parse_pages, parse_tags,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct Masonry {
    info: SourceInfo,
    base_url: String,
    net: Net,
    now: Clock,
    filters: Mutex<FilterCache>,
}

impl Masonry {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            name: site.name,
            lang: site.lang,
            supports_latest: true,
            is_configurable: false,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            info,
            base_url: site.base_url,
            net,
            now,
            filters: Mutex::default(),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.base_url).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn entry_url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    async fn get_doc(&self, request: Request) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(request).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn grid(&self, page: i32, content: &str, sort: &str) -> Result<MangasPage, SourceError> {
        let mut url = self.base()?;
        url.set_path("/gridapi/");
        url.query_pairs_mut()
            .append_pair("content", content)
            .append_pair("sort", sort)
            .append_pair("mpage", &page.to_string());
        let request = Request::get(url.as_str().replace('+', "%20"))
            .header("Accept", "*/*")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Site", "same-origin");
        let (document, base) = self.get_doc(request).await?;
        parse_listing(&document, &base, true)
    }

    async fn text_search(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = self.base()?;
        url.set_path("/search/post/");
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid search base URL".to_owned()))?
            .pop_if_empty()
            .extend([query, "mpage", &page.to_string(), ""]);
        let (document, base) = self.get_doc(Request::get(url.as_str())).await?;
        parse_listing(&document, &base, false)
    }

    async fn search_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let base = self.base()?;
        let Some(path) = gallery_path(url, &base) else {
            return Ok(MangasPage::default());
        };
        let (document, base) = self.get_doc(Request::get(self.entry_url(&path))).await?;
        let Some(first) = gallery_links(&document)?.into_iter().next() else {
            return Ok(MangasPage::default());
        };
        let heading = document
            .select(&parse_selector("header h1")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing gallery title".to_owned()))?;
        let mut manga = parse_details(&document, &base)?;
        manga.url = path;
        manga.title = Some(crate::html::jsoup_text(heading));
        manga.thumbnail_url = first
            .select(&parse_selector("img")?)
            .next()
            .map(|img| image_url(img, &base));
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }

    async fn load_tags(&self) -> Result<Vec<Tag>, SourceError> {
        let (document, _) = self
            .get_doc(Request::get(self.entry_url("/sort/newest/")))
            .await?;
        parse_tags(&document)
    }

    async fn tags(&self) -> Option<Vec<Tag>> {
        let mut cache = self.filters.lock().await;
        let previous = cache.tags.clone();
        if cache.needs_refresh((self.now)()) {
            cache.record(self.load_tags().await, (self.now)());
            drop(cache);
        }
        previous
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

fn gallery_path(url: &Url, base: &Url) -> Option<String> {
    fn bare_host(url: &Url) -> &str {
        let host = url.host_str().unwrap_or_default();
        host.strip_prefix("www.").unwrap_or(host)
    }

    if bare_host(url) != bare_host(base) {
        return None;
    }
    let mut slugs = url.path_segments()?.filter(|segment| !segment.is_empty());
    let slug = slugs.next()?;
    if slugs.next().is_some() {
        return None;
    }
    let decoded = percent_decode_str(slug).decode_utf8_lossy();
    Some(format!("/{decoded}/"))
}

#[async_trait]
impl Source for Masonry {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.grid(page, "updates", "trending").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.grid(page, "updates", "newest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.search_url(&url).await;
        }
        if !query.trim().is_empty() {
            return self.text_search(page, query.trim()).await;
        }
        let tags = if tag_changes(filters).next().is_some() {
            let cached = self.filters.lock().await.tags.clone();
            match cached {
                Some(tags) => tags,
                None => self.load_tags().await.unwrap_or_default(),
            }
        } else {
            Vec::new()
        };
        self.grid(page, &grid_content(filters, &tags)?, "filter")
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(self.tags().await.as_deref()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "manga update called with nothing to fetch".to_owned(),
            ));
        }
        let (document, base) = self
            .get_doc(Request::get(self.entry_url(&manga.url)))
            .await?;
        Ok(MangaUpdate {
            manga: parse_details(&document, &base)?,
            chapters: vec![SChapter {
                url: manga.url,
                name: "Gallery".to_owned(),
                chapter_number: -1.0,
                ..SChapter::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| self.entry_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(self.entry_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .get_doc(Request::get(self.entry_url(&chapter.url)))
            .await?;
        parse_pages(&document, &base)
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
        let fetched = self.fetch_to_file(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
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
    fn gallery_urls_require_the_same_host_and_one_slug() {
        let base = Url::parse("https://www.example.com").unwrap();
        let path = |url| gallery_path(&Url::parse(url).unwrap(), &base);
        assert_eq!(
            path("https://example.com//a%20b/?q=1").as_deref(),
            Some("/a b/")
        );
        assert_eq!(path("https://www.example.com/a/b"), None);
        assert_eq!(path("https://elsewhere.example/a"), None);
    }
}
