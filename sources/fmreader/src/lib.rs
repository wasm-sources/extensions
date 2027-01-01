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

use crate::filters::{build_filters, parse_filter_changes};
use crate::html::{doc_base_url, parse_selector, strip_domain};
use crate::parse::{
    extract_ddos_key, extract_mid, parse_chapters, parse_details, parse_manga_list,
    parse_manga_title, parse_pages, substring_after, substring_before,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:150.0) Gecko/20100101 Firefox/150.0";

pub struct FMReader {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    ddos_key: Mutex<Option<String>>,
}

impl FMReader {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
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
            now,
            ddos_key: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn popular_url(&self, page: i32) -> String {
        if self.config.has(Quirk::FullListUrlParams) {
            return format!(
                "{}/manga-list.html?listType=pagination&page={page}&artist=&author=&group=&m_status=&name=&genre=&ungenre=&magazine=&sort=views&sort_type=DESC",
                self.config.base_url
            );
        }
        format!(
            "{}/{}?listType=pagination&page={page}&{}&sort_type=DESC",
            self.config.base_url, self.config.request_path, self.config.popular_sort
        )
    }

    fn latest_url(&self, page: i32) -> String {
        if self.config.has(Quirk::ShortLatestUrl) {
            return format!(
                "{}/manga-list.html?page={page}&sort=last_update",
                self.config.base_url
            );
        }
        if self.config.has(Quirk::FullListUrlParams) {
            return format!(
                "{}/manga-list.html?listType=pagination&page={page}&artist=&author=&group=&m_status=&name=&genre=&ungenre=&magazine=&sort=last_update&sort_type=DESC",
                self.config.base_url
            );
        }
        format!(
            "{}/{}?listType=pagination&page={page}&sort=last_update&sort_type=DESC",
            self.config.base_url, self.config.request_path
        )
    }

    fn search_url(&self, page: i32, query: &str, filters: &[FilterChange]) -> String {
        let params = parse_filter_changes(filters);
        let page_str = page.to_string();
        let included = params.included_genres.join(",");
        let excluded = params.excluded_genres.join(",");
        let mut pairs: Vec<(&str, &str)> = vec![
            ("name", query),
            ("page", &page_str),
            ("author", &params.author),
            ("group", &params.group),
            ("m_status", params.status),
            ("sort", params.sort),
        ];
        if params.ascending {
            pairs.push(("sort_type", "ASC"));
        }
        pairs.push(("genre", &included));
        pairs.push(("ungenre", &excluded));
        let mut out = format!("{}/{}?", self.config.base_url, self.config.request_path);
        for (key, value) in pairs {
            out.push('&');
            out.push_str(key);
            out.push('=');
            encode_query_component(value, &mut out);
        }
        out
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    fn build_request(&self, url: String, referer: Option<&str>) -> Request {
        let mut req = Request::get(url).header("User-Agent", USER_AGENT).header(
            "Referer",
            referer.map_or_else(|| format!("{}/", self.config.base_url), ToOwned::to_owned),
        );
        let mut cookies = Vec::new();
        if self.config.has(Quirk::SmartlinkCookie) {
            cookies.push("smartlink_shown=1".to_owned());
        }
        if let Ok(guard) = self.ddos_key.lock()
            && let Some(key) = guard.as_ref()
        {
            cookies.push(format!("ct_anti_ddos_key={key}"));
        }
        if !cookies.is_empty() {
            req = req.header("Cookie", cookies.join("; "));
        }
        req
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let mut response = self
            .net
            .send(self.build_request(url.clone(), None))
            .await?
            .success()?;
        if self.config.has(Quirk::DdosKeyChallenge)
            && response.code == 200
            && response
                .header("Content-Type")
                .is_some_and(|ct| ct.contains("text/html"))
        {
            let text = response.text();
            if let Some(key) = extract_ddos_key(&text) {
                if let Ok(mut guard) = self.ddos_key.lock() {
                    *guard = Some(key);
                }
                response = self
                    .net
                    .send(self.build_request(url, None))
                    .await?
                    .success()?;
            }
        }
        let final_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &final_url)?;
        Ok((doc, base, final_url))
    }

    async fn fetch_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base, _) = self.get_doc(url).await?;
        parse_manga_list(&self.config, &doc, &base)
    }

    async fn fetch_controller_chapters(
        &self,
        manga: &SManga,
    ) -> Result<Option<Vec<SChapter>>, SourceError> {
        let now_ms = (self.now)();
        if self.config.has(Quirk::ControllerChaptersByMid) {
            let mid = extract_mid(&manga.url)
                .ok_or_else(|| SourceError::Other("Could not find manga id".to_owned()))?;
            let url = format!(
                "{}/app/manga/controllers/cont.Listchapter.php?mid={mid}",
                self.config.base_url
            );
            let (doc, base, _) = self.get_doc(url).await?;
            return Ok(Some(parse_chapters(&self.config, &doc, &base, now_ms)?));
        }
        if self.config.has(Quirk::ControllerChaptersBySlug) {
            let slug = substring_before(substring_after(&manga.url, "/manga-"), ".html");
            let url = format!(
                "{}/app/manga/controllers/cont.Listchapter.php?slug={slug}",
                self.config.base_url
            );
            let (doc, _, _) = self.get_doc(url).await?;
            let base = self.base()?;
            return Ok(Some(parse_chapters(&self.config, &doc, &base, now_ms)?));
        }
        Ok(None)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let (doc, doc_base, _) = self.get_doc(url.to_string()).await?;
        let Some(title) = parse_manga_title(&self.config, &doc)? else {
            return Ok(None);
        };
        let mut details = parse_details(&self.config, &doc, &doc_base)?;
        details.url = strip_domain(url.as_str());
        if self.config.has(Quirk::NihonKuniSlugUrl) {
            let slug_sel = parse_selector(".h0rating[slug]")?;
            if let Some(slug) = doc.select(&slug_sel).next().and_then(|el| el.attr("slug")) {
                details.url = format!("/manga-{slug}.html");
            }
        }
        details.title = Some(title);
        Ok(Some(details))
    }

    async fn fetch_to_file(
        &self,
        url: &str,
        referer: Option<&str>,
    ) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.build_request(url.to_owned(), referer))
            .await?
            .success()?
            .into_fetched())
    }
}

fn encode_query_component(input: &str, out: &mut String) {
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for FMReader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(self.popular_url(page)).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(self.latest_url(page)).await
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
        self.fetch_list(self.search_url(page, query, filters)).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, inline_chapters) = {
            let (doc, base, _) = self.get_doc(self.manga_url(&manga)).await?;
            let mut details = parse_details(&self.config, &doc, &base)?;
            details.url.clone_from(&manga.url);
            details.title.clone_from(&manga.title);
            details.initialized = true;
            let inline = if self.config.has(Quirk::ControllerChaptersByMid)
                || self.config.has(Quirk::ControllerChaptersBySlug)
            {
                None
            } else {
                Some(parse_chapters(&self.config, &doc, &base, (self.now)())?)
            };
            (details, inline)
        };
        let chapters = match inline_chapters {
            Some(list) => list,
            None => self
                .fetch_controller_chapters(&manga)
                .await?
                .unwrap_or_default(),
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
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (controller_url, final_url, inline_pages) = {
            let (doc, base, final_url) = self.get_doc(self.chapter_url(chapter)).await?;
            if self.config.has(Quirk::ControllerPagesListImg) {
                let sel = parse_selector("#chapter")?;
                let chapter_id = doc
                    .select(&sel)
                    .next()
                    .and_then(|el| el.attr("value"))
                    .ok_or_else(|| SourceError::Other("Could not find chapter id".to_owned()))?;
                let url = format!(
                    "{}/app/manga/controllers/cont.listImg.php?cid={chapter_id}",
                    self.config.base_url
                );
                (Some((url, true)), final_url, None)
            } else if self.config.has(Quirk::ControllerPagesImagesChap) {
                let sel = parse_selector("input[name=chapter]#chapter")?;
                let chapter_id = doc
                    .select(&sel)
                    .next()
                    .and_then(|el| el.attr("value"))
                    .ok_or_else(|| SourceError::Other("Could not find chapter id".to_owned()))?;
                let url = format!(
                    "{}/app/manga/controllers/cont.imagesChap.php?cid={chapter_id}",
                    self.config.base_url
                );
                (Some((url, false)), final_url, None)
            } else {
                let pages = parse_pages(&self.config, &doc, &base, &final_url)?;
                (None, final_url, Some(pages))
            }
        };
        if let Some(pages) = inline_pages {
            return Ok(pages);
        }
        let Some((url, use_controller_url)) = controller_url else {
            return Ok(Vec::new());
        };
        let (img_doc, img_base, img_url) = self.get_doc(url).await?;
        let page_url = if use_controller_url {
            &img_url
        } else {
            &final_url
        };
        parse_pages(&self.config, &img_doc, &img_base, page_url)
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
        let referer = self
            .config
            .has(Quirk::ChapterRefererForImages)
            .then_some(page.url.as_str());
        let fetched = self.fetch_to_file(&url, referer).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url, None).await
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
    fn builds_expected_list_and_search_urls() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);

        let rawlh = FMReader::new(
            sites::site("rawlh").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        assert_eq!(
            rawlh.popular_url(1),
            "https://weloma.net/manga-list.html?listType=pagination&page=1&sort=views&sort_type=DESC"
        );
        assert_eq!(
            rawlh.latest_url(1),
            "https://weloma.net/manga-list.html?listType=pagination&page=1&sort=last_update&sort_type=DESC"
        );
        assert_eq!(
            rawlh.search_url(1, "love", &[]),
            "https://weloma.net/manga-list.html?&name=love&page=1&author=&group=&m_status=&sort=views&genre=&ungenre="
        );

        let love4u = FMReader::new(
            sites::site("welovemangaone").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        assert_eq!(
            love4u.latest_url(1),
            "https://love4u.net/manga-list.html?page=1&sort=last_update"
        );

        let nihonkuni = FMReader::new(sites::site("nihonkuni").unwrap(), net, clock);
        assert_eq!(
            nihonkuni.popular_url(2),
            "https://nihonkuni.com/manga-list.html?listType=pagination&page=2&artist=&author=&group=&m_status=&name=&genre=&ungenre=&magazine=&sort=views&sort_type=DESC"
        );
    }
}
