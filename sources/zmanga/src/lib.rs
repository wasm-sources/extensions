mod date;
mod filters;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{
    build_ranker_filters, build_standard_filters, parse_ranker_genre, parse_standard_changes,
};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};
use crate::parse::{
    parse_chapters, parse_details, parse_genres, parse_manga_list, parse_pages,
    parse_ranker_latest, parse_ranker_popular, parse_ranker_search,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Custom Base URL";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Leave blank to use the default URL.";

pub struct ZManga {
    now: Clock,
    config: Site,
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<(String, String)>>>,
    base_url_override: Mutex<Option<String>>,
}

impl ZManga {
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
            now,
            info,
            net,
            genres: Mutex::new(None),
            base_url_override: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        if self.config.custom_base_url
            && let Ok(guard) = self.base_url_override.lock()
            && let Some(url) = guard.as_ref()
        {
            return url.clone();
        }
        self.config.base_url.clone()
    }

    fn base(&self) -> Result<Url, SourceError> {
        let raw = self.current_base_url();
        Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid base url {raw}: {error}")))
    }

    fn page_path_segment(page: i32) -> String {
        if page > 1 {
            format!("page/{page}/")
        } else {
            String::new()
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.current_base_url(), chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Ok(guard) = self.genres.lock()
            && let Some(genres) = guard.as_ref()
        {
            return Ok(genres.clone());
        }
        let url = format!("{}/{}/", self.current_base_url(), self.config.search_path);
        let (doc, _) = self.get_doc(url).await?;
        let genres = parse_genres(&doc, self.config.has_quirk(Quirk::ShiroDoujin))?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn fetch_update(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let details = if self.config.has_quirk(Quirk::ShiroDoujin) {
            parse::shiro_details(&doc, &base)?
        } else {
            parse_details(&doc, &base)?
        };
        let chapters = parse_chapters(&doc, &base, &self.config, (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if self.config.has_quirk(Quirk::MangapoiDeeplink) {
            return self.mangapoi_manga_by_url(url).await;
        }
        if self.config.has_quirk(Quirk::RankerManga) {
            return self.ranker_manga_by_url(url).await;
        }
        if self.config.has_quirk(Quirk::HaremManga) {
            return self.harem_manga_by_url(url).await;
        }
        Err(SourceError::Other(
            "getMangaByUrl not implemented".to_owned(),
        ))
    }

    async fn harem_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let (series_link, fallback) = {
            let (page, page_base) = self.get_doc(url.to_string()).await?;
            let sel = parse_selector("#chSidenav .coverz a")?;
            let link = page
                .select(&sel)
                .next()
                .map(|link| abs_url(&page_base, link, "href"))
                .filter(|href| !href.is_empty());
            if link.is_some() {
                (link, None)
            } else {
                let title_sel = parse_selector(".series-title h2")?;
                let parsed =
                    if let Some(series_title) = page.select(&title_sel).next().map(jsoup_text) {
                        let mut details = parse_details(&page, &page_base)?;
                        page_base.path().clone_into(&mut details.url);
                        details.title = Some(series_title);
                        Some(details)
                    } else {
                        None
                    };
                (None, parsed)
            }
        };
        let Some(mut details) = (if let Some(link) = series_link {
            let (doc, doc_base) = self.get_doc(link).await?;
            let title_sel = parse_selector(".series-title h2")?;
            let Some(series_title) = doc.select(&title_sel).next().map(jsoup_text) else {
                return Ok(None);
            };
            let mut details = parse_details(&doc, &doc_base)?;
            doc_base.path().clone_into(&mut details.url);
            details.title = Some(series_title);
            Some(details)
        } else {
            fallback
        }) else {
            return Ok(None);
        };
        details.initialized = true;
        Ok(Some(details))
    }

    async fn mangapoi_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let first_segment = url.path_segments().and_then(|mut segments| segments.next());
        let series_url = if first_segment == Some("series") {
            url.to_string()
        } else {
            let (doc, doc_base) = self.get_doc(url.to_string()).await?;
            let sel = parse_selector("#chapnav a[href*=\"/series/\"]")?;
            let Some(link) = doc.select(&sel).next() else {
                return Ok(None);
            };
            let href = abs_url(&doc_base, link, "href");
            if href.is_empty() {
                return Ok(None);
            }
            href
        };
        let (doc, doc_base) = self.get_doc(series_url.clone()).await?;
        let title_sel = parse_selector(".series-title h2")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
        let mut details = parse_details(&doc, &doc_base)?;
        details.url = strip_domain(&series_url);
        details.title = Some(title);
        Ok(Some(details))
    }

    async fn ranker_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        let url_host = url.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h));
        let base_host = base.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h));
        if url_host != base_host {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect());
        let series_path = match segments.as_slice() {
            ["series", slug] => format!("/series/{slug}/"),
            [slug] => {
                let chapter_url = format!("{}/{slug}/", self.current_base_url());
                let (doc, doc_base) = self.get_doc(chapter_url).await?;
                let sel = parse_selector("#chSidenav .coverz a[href*=\"/series/\"]")?;
                let Some(link) = doc.select(&sel).next() else {
                    return Ok(None);
                };
                let href = abs_url(&doc_base, link, "href");
                let Ok(parsed) = Url::parse(&href) else {
                    return Ok(None);
                };
                parsed.path().to_owned()
            }
            _ => return Ok(None),
        };
        let resolved = base.join(&series_path).map_err(|error| {
            SourceError::Other(format!("invalid series path {series_path}: {error}"))
        })?;
        let (doc, doc_base) = self.get_doc(resolved.to_string()).await?;
        let title_sel = parse_selector("div.series-titlex h2")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
        let mut details = parse_details(&doc, &doc_base)?;
        details.url = series_path;
        details.title = Some(title);
        details.initialized = true;
        Ok(Some(details))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        if !self.config.custom_base_url {
            return Vec::new();
        }
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current.clone()),
            default: Some(self.config.base_url.clone()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
            text: Some(current),
        }]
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn sanitize_base_url(input: &str) -> Option<String> {
    let url = Url::parse(input.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let port_str = url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    Some(format!("{}://{host}{port_str}", url.scheme()))
}

#[async_trait]
impl Source for ZManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::RankerManga) {
            let (doc, base) = self.get_doc(self.current_base_url()).await?;
            return parse_ranker_popular(&doc, &base);
        }
        let url = format!(
            "{}/{}/{}?order=popular",
            self.current_base_url(),
            self.config.search_path,
            Self::page_path_segment(page)
        );
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, self.config.has_quirk(Quirk::ShiroDoujin))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.config.has_quirk(Quirk::RankerManga) {
            let url = format!(
                "{}/{}",
                self.current_base_url(),
                Self::page_path_segment(page)
            );
            let (doc, base) = self.get_doc(url).await?;
            return parse_ranker_latest(&doc, &base);
        }
        let url = format!(
            "{}/{}/{}?order=update",
            self.current_base_url(),
            self.config.search_path,
            Self::page_path_segment(page)
        );
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, self.config.has_quirk(Quirk::ShiroDoujin))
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
        if self.config.has_quirk(Quirk::RankerManga) {
            let mut url = Url::parse(&format!(
                "{}/{}",
                self.current_base_url(),
                Self::page_path_segment(page)
            ))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("s", query.trim());
                if let Some(slug) = parse_ranker_genre(filters) {
                    pairs.append_pair("genre", slug);
                }
            }
            let (doc, base) = self.get_doc(url.to_string()).await?;
            return parse_ranker_search(&doc, &base);
        }
        let state = parse_standard_changes(&self.config, filters);
        let url = if query.trim().is_empty() && state.project_only {
            format!(
                "{}{}/page/{page}",
                self.current_base_url(),
                self.config.project_page_string
            )
        } else {
            let mut parsed = Url::parse(&format!(
                "{}/{}/{}",
                self.current_base_url(),
                self.config.search_path,
                Self::page_path_segment(page)
            ))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            let genres = if state.genre_indices.is_empty() {
                Vec::new()
            } else {
                self.load_genres().await?
            };
            {
                let mut pairs = parsed.query_pairs_mut();
                pairs
                    .append_pair("title", query)
                    .append_pair("author", &state.author)
                    .append_pair("yearx", &state.year)
                    .append_pair("status", &state.status)
                    .append_pair("type", &state.series_type)
                    .append_pair("order", &state.order);
                for index in &state.genre_indices {
                    if let Some((id, _)) = genres.get(*index) {
                        pairs.append_pair("genre[]", id);
                    }
                }
            }
            parsed.to_string()
        };
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, self.config.has_quirk(Quirk::ShiroDoujin))
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.config.has_quirk(Quirk::RankerManga) {
            return Ok(build_ranker_filters());
        }
        if !self.config.supports_filter_fetching {
            return Ok(build_standard_filters(&self.config, None, false));
        }
        if let Some(genres) = self.cached_genres() {
            return Ok(build_standard_filters(&self.config, Some(&genres), false));
        }
        let _preload = self.load_genres().await;
        Ok(build_standard_filters(&self.config, None, true))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga).await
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
        parse_pages(&doc, &base, &self.config)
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if self.config.custom_base_url
            && position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url_override.lock()
        {
            if text.trim().is_empty() {
                *guard = None;
            } else if let Some(sanitized) = sanitize_base_url(&text) {
                *guard = Some(sanitized);
            }
        }
        Ok(self.build_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_custom_base_urls() {
        assert_eq!(
            sanitize_base_url("https://mangapoi.io:443/series/abc"),
            Some("https://mangapoi.io".to_owned())
        );
        assert_eq!(
            sanitize_base_url("http://example.com:8080/x"),
            Some("http://example.com:8080".to_owned())
        );
        assert_eq!(sanitize_base_url("ftp://example.com"), None);
        assert_eq!(sanitize_base_url("not a url"), None);
    }

    #[tokio::test]
    async fn custom_base_url_preference_updates_urls() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = ZManga::new(sites::site("mangapoi").unwrap(), net, clock);
        assert!(source.info().is_configurable);
        let prefs = source.preferences().await?;
        assert_eq!(prefs.len(), 1);
        source
            .set_preference(
                0,
                PrefValue::Text("https://mirror.mangapoi.io/foo".to_owned()),
            )
            .await?;
        assert_eq!(source.current_base_url(), "https://mirror.mangapoi.io");
        source
            .set_preference(0, PrefValue::Text(String::new()))
            .await?;
        assert_eq!(source.current_base_url(), "https://mangapoi.io");
        Ok(())
    }
}
