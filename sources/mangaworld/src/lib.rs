mod date;
mod filters;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{apply_filters, build_filter_list};
use crate::html::doc_base_url;
use crate::parse::{parse_chapter_list, parse_manga_details, parse_mangas_page, parse_page_list};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const IMAGE_USER_AGENT: &str = "Mozilla/5.0 (Linux; U; Android 4.1.1; en-gb; Build/KLP) AppleWebKit/534.30 (KHTML, like Gecko) Version/4.0 Safari/534.30";

static COOKIE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"document\.cookie="(MWCookie[^"]+)"#).ok());

pub struct MangaWorld {
    config: Site,
    info: SourceInfo,
    net: Net,
    cookie: Mutex<Option<String>>,
}

impl MangaWorld {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            cookie: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn build_request(&self, url: &str) -> Request {
        let mut req = Request::get(url);
        if let Ok(guard) = self.cookie.lock()
            && let Some(cookie) = guard.as_deref()
        {
            req = req.header("Cookie", cookie);
        }
        req
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(self.build_request(&url)).await?;
        let response = if let Some(cookie) = extract_challenge_cookie(&response) {
            if let Ok(mut guard) = self.cookie.lock() {
                *guard = Some(cookie.clone());
            }
            let retry = Request::get(&url).header("Cookie", &cookie);
            self.net.send(retry).await?.success()?
        } else {
            response.success()?
        };
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("manga") || segments.len() < 3 {
            return Ok(None);
        }
        let manga_url = format!(
            "/{}/{}/{}",
            *segments.first().ok_or(SourceError::NotFound)?,
            *segments.get(1).ok_or(SourceError::NotFound)?,
            *segments.get(2).ok_or(SourceError::NotFound)?
        );
        let (doc, doc_base) = self
            .get_doc(format!("{}{manga_url}", self.config.base_url))
            .await?;
        let mut details = parse_manga_details(&doc, &doc_base)?;
        details.url = manga_url;
        details.initialized = true;
        Ok(Some(details))
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        url.set_path("/archive");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            if !query.is_empty() {
                pairs.append_pair("keyword", query);
            }
        }
        apply_filters(filters, &mut url);
        Ok(url)
    }
}

fn extract_challenge_cookie(response: &Response) -> Option<String> {
    if let Some(content_type) = header_value(response, "content-type")
        && content_type
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
    {
        return None;
    }
    if header_value(response, "vary").is_some() {
        return None;
    }
    let body = response.text();
    let re = COOKIE_RE.as_ref()?;
    re.captures(&body)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
}

fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for MangaWorld {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/archive?sort=most_read&page={page}",
            self.config.base_url
        );
        let (doc, base) = self.get_doc(url).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/?page={page}", self.config.base_url);
        let (doc, base) = self.get_doc(url).await?;
        parse_mangas_page(&doc, &base)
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
        let url = self.search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(url.into()).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filter_list())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let updated_manga = if fetch_details {
            let mut details = parse_manga_details(&doc, &base)?;
            details.initialized = true;
            details
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            parse_chapter_list(&doc, &base)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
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
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_page_list(&doc, &base)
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
        let fetched = self
            .net
            .send(Request::get(&url).header("User-Agent", IMAGE_USER_AGENT))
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
    fn extracts_challenge_cookie_only_when_vary_is_absent() {
        let challenge = Response {
            code: 200,
            url: "https://www.mangaworld.me/".to_owned(),
            headers: vec![("Content-Type".to_owned(), "text/html".to_owned())],
            body: br#"<script>document.cookie="MWCookie=abc123; path=/";</script>"#.to_vec(),
        };
        assert_eq!(
            extract_challenge_cookie(&challenge).as_deref(),
            Some("MWCookie=abc123; path=/")
        );

        let with_vary = Response {
            headers: vec![("Vary".to_owned(), "Accept-Encoding".to_owned())],
            ..challenge.clone()
        };
        assert_eq!(extract_challenge_cookie(&with_vary), None);

        let image = Response {
            headers: vec![("Content-Type".to_owned(), "image/png".to_owned())],
            ..challenge
        };
        assert_eq!(extract_challenge_cookie(&image), None);
    }

    #[test]
    fn builds_search_url_with_default_sort() -> Result<(), SourceError> {
        let source = MangaWorld::new(
            sites::site("mangaworld").map_err(SourceError::Other)?,
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        assert_eq!(
            source.search_url(2, "love", &[])?.as_str(),
            "https://www.mangaworld.me/archive?page=2&keyword=love&sort="
        );
        Ok(())
    }
}
