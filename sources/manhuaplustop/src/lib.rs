mod date;
mod html;
mod markdown;
mod parse;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::parse::{
    ImageList, chapter_selector, parse_chapter, parse_details, parse_manga_page, parse_page_list,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhuaplus.top";
const SOURCE_ID: i64 = 8_481_144_117_764_948_107;
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

pub struct ManhuaPlusTop {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl ManhuaPlusTop {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ManhuaPlus.top".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ManhuaPlus.top ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn all_manga(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/all-manga/{page}/?sort={sort}");
        let (doc, base, _) = self.get_doc(url).await?;
        parse_manga_page(&doc, &base)
    }

    async fn chapter_id(&self, chapter_url: &str) -> Result<String, SourceError> {
        let (doc, _, _) = self.get_doc(chapter_url.to_owned()).await?;
        let selector = Selector::parse("script")
            .map_err(|error| SourceError::Other(format!("invalid script selector: {error}")))?;
        for script in doc.select(&selector) {
            let data: String = script.text().collect();
            if data.contains("const CHAPTER_ID")
                && let Some(captures) = CHAPTER_ID_RE.as_ref().and_then(|re| re.captures(&data))
                && let Some(id) = captures.get(1)
            {
                return Ok(id.as_str().to_owned());
            }
        }
        Err(SourceError::Other("missing chapter id".to_owned()))
    }
}

static CHAPTER_ID_RE: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"CHAPTER_ID\s*=\s*(\d+)").ok());

#[must_use]
pub fn search_url(query: &str, page: i32) -> String {
    let mut url = format!("{BASE_URL}/search/{page}/?keyword=");
    url.push_str(&encode_query_component(query));
    url
}

#[must_use]
pub fn filter_url(page: i32) -> String {
    format!("{BASE_URL}/filter/{page}/")
}

fn encode_query_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let keeps_escape = bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit);
            out.push_str(if keeps_escape { "%" } else { "%25" });
            index += 1;
            continue;
        }
        let reserved = matches!(byte, b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=');
        if reserved || !(0x20..=0x7e).contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
        index += 1;
    }
    out
}

#[async_trait]
impl Source for ManhuaPlusTop {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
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
        self.all_manga(page, "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.all_manga(page, "latest-updated").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            filter_url(page)
        } else {
            search_url(query, page)
        };
        let (doc, base, _) = self.get_doc(url).await?;
        parse_manga_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_doc(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url = manga.url;
        let chapter_selector = chapter_selector()?;
        let mut chapters = Vec::new();
        for element in doc.select(&chapter_selector) {
            chapters.push(parse_chapter(element, &base, (self.now)())?);
        }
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let chapter_id = self.chapter_id(&chapter_url).await?;
        let request = Request::post(
            format!("{BASE_URL}/ajax/image/list/chap/{chapter_id}"),
            Vec::new(),
        )
        .header("Accept", "application/json, text/javascript, */*; q=0.01")
        .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let images: ImageList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid image list: {error}")))?;
        let base = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        parse_page_list(&images.html, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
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
    use serde_json::Map;

    use super::*;

    #[test]
    fn search_urls_carry_the_keyword_and_page() {
        assert_eq!(
            search_url("love", 1),
            "https://manhuaplus.top/search/1/?keyword=love"
        );
        assert_eq!(
            search_url("a b", 2),
            "https://manhuaplus.top/search/2/?keyword=a%20b"
        );
        assert_eq!(
            search_url("50%", 1),
            "https://manhuaplus.top/search/1/?keyword=50%25"
        );
    }

    #[test]
    fn browsable_urls_match_the_site_layout() {
        assert_eq!(filter_url(1), "https://manhuaplus.top/filter/1/");
        assert_eq!(
            ManhuaPlusTop::chapter_url(&SChapter {
                url: "/manga/x/chapter-1".to_owned(),
                name: String::new(),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            }),
            "https://manhuaplus.top/manga/x/chapter-1"
        );
    }
}
