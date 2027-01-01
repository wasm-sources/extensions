mod date;
mod html;
mod parse;
mod search;
pub mod sites;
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
use url::{Url, form_urlencoded};

use crate::html::doc_base_url;
use crate::parse::{
    extract_csrf, gallery_id, input_id_value, parse_chapters, parse_image_url, parse_manga_details,
    parse_page_list_cover_sibling_webp, parse_page_list_dummy, parse_page_list_hentaiclap,
    parse_page_list_hentairox, parse_page_list_json, parse_page_list_page_by_page,
    parse_popular_or_latest, parse_random_entry, parse_search, parse_sidebar, parse_thumb_urls,
    thumb_urls_to_pages, total_pages,
};
use crate::search::{
    add_page_uri, advanced_search_url, basic_search_url, build_filters, decode_search_state,
    intermediate_search_url, latest_updates_url, nhentaito_search_url, popular_manga_url,
    sort_orders, speechless_search_url,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PREF_SHORT_TITLE: &str = "pref_short_title";
const PREF_MIRROR: &str = "preferred_mirror";
const SIDEBAR_PATH: &str = "includes/sidebar.php";

pub struct GalleryAdults {
    site: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    csrf_token: Mutex<Option<String>>,
    short_title: Mutex<bool>,
    mirror_idx: Mutex<usize>,
}

impl GalleryAdults {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let display_name = format!("{} ({})", site.name, site.lang.to_uppercase());
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: site.supports_latest,
            is_configurable: true,
            display_name,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            site,
            info,
            net,
            now,
            csrf_token: Mutex::new(None),
            short_title: Mutex::new(false),
            mirror_idx: Mutex::new(0),
        }
    }

    fn base_url(&self) -> String {
        if !self.site.mirrors.is_empty()
            && let Ok(guard) = self.mirror_idx.lock()
            && let Some(mirror) = self.site.mirrors.get(*guard)
        {
            return mirror.clone();
        }
        self.site.base_url.clone()
    }

    fn is_short_title(&self) -> bool {
        self.short_title.lock().is_ok_and(|guard| *guard)
    }

    fn store_csrf(&self, token: Option<String>) {
        if let Some(tok) = token
            && let Ok(mut guard) = self.csrf_token.lock()
        {
            *guard = Some(tok);
        }
    }

    fn xhr_post(&self, url: String, pairs: &[(&str, &str)]) -> Request {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let mut req = Request::post(url, body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest");
        if self.site.has_quirk(Quirk::HentaiFoxCsrf)
            && let Ok(guard) = self.csrf_token.lock()
            && let Some(token) = guard.as_deref()
        {
            req = req.header("X-Csrf-Token", token);
        }
        req
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        if self.site.has_quirk(Quirk::HentaiFoxChapterUrl) && chapter.url.starts_with("http") {
            let before_hash = chapter.url.split('#').next().unwrap_or(&chapter.url);
            let id = before_hash
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            return format!("{}/{}/{id}/", self.base_url(), self.site.id_prefix_uri);
        }
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        if self.site.has_quirk(Quirk::OverloadCheck)
            && body.contains("Overload... Please use the advanced search")
        {
            return Err(SourceError::Other(
                "IMHentai search is overloaded try again later".to_owned(),
            ));
        }
        let doc = Html::parse_document(&body);
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn get_manga_by_id(&self, id: &str) -> Result<SManga, SourceError> {
        let suffix = if self.site.has_quirk(Quirk::MangaByIdTrailingSlash) {
            "/"
        } else {
            ""
        };
        let url = format!(
            "{}/{}/{id}{suffix}",
            self.base_url(),
            self.site.id_prefix_uri
        );
        let (doc, base, _) = self.get_doc(url).await?;
        let mut manga = parse_manga_details(&doc, &base, &self.site, self.is_short_title())?;
        manga.url = format!("/{}/{id}/", self.site.id_prefix_uri);
        Ok(manga)
    }

    fn plan_page_list_alt(
        &self,
        doc: &Html,
        base: &Url,
        base_url: &str,
    ) -> Result<PageListPlan, SourceError> {
        if self.site.parsing_image_page_by_page {
            return Ok(PageListPlan::Done(parse_page_list_page_by_page(
                doc, base_url, &self.site,
            )?));
        }
        let total_str = total_pages(doc, &self.site)?;
        let thumb_sel = format!("{} a", self.site.thumbnail_selector);
        let pages = parse_thumb_urls(doc, base, &thumb_sel)?;
        if let Ok(total) = total_str.trim().parse::<usize>()
            && total > pages.len()
        {
            let pairs = self.build_page_request_pairs(doc, &total_str, pages.len())?;
            let dummy = parse_page_list_dummy(doc, base, base_url, &self.site)?;
            return Ok(PageListPlan::FetchMore {
                initial: pages,
                pairs,
                dummy,
            });
        }
        Ok(PageListPlan::Done(thumb_urls_to_pages(&pages)))
    }

    fn build_page_request_pairs(
        &self,
        doc: &Html,
        total_str: &str,
        loaded_pages: usize,
    ) -> Result<Vec<(String, String)>, SourceError> {
        let token = extract_csrf(doc).unwrap_or_default();
        let load_id = input_id_value(doc, &self.site.load_id_selector)?;
        let load_dir = input_id_value(doc, &self.site.load_dir_selector)?;
        let visible = loaded_pages.to_string();
        let mut pairs = if self.site.has_quirk(Quirk::AsmHentaiPageForm) {
            vec![
                ("id".to_owned(), load_id),
                ("dir".to_owned(), load_dir),
                ("visible_pages".to_owned(), visible),
                ("t_pages".to_owned(), total_str.to_owned()),
                ("type".to_owned(), "2".to_owned()),
            ]
        } else {
            let gid = gallery_id(doc, &self.site)?;
            vec![
                ("u_id".to_owned(), gid),
                ("g_id".to_owned(), load_id),
                ("img_dir".to_owned(), load_dir),
                ("visible_pages".to_owned(), visible),
                ("total_pages".to_owned(), total_str.to_owned()),
                ("type".to_owned(), "2".to_owned()),
            ]
        };
        if !token.trim().is_empty() {
            pairs.push(("_token".to_owned(), token));
        }
        if !self.site.has_quirk(Quirk::AsmHentaiPageForm) {
            let server_num = input_id_value(doc, &self.site.server_selector)?;
            if !server_num.trim().is_empty() {
                pairs.push(("server".to_owned(), server_num));
            }
        }
        Ok(pairs)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let mut prefs = Vec::new();
        if !self.site.mirrors.is_empty() {
            let idx = self.mirror_idx.lock().map_or(0, |g| *g);
            let entries: Vec<String> = self
                .site
                .mirrors
                .iter()
                .map(|m| {
                    Url::parse(m)
                        .ok()
                        .and_then(|u| u.host_str().map(str::to_owned))
                        .unwrap_or_else(|| m.clone())
                })
                .collect();
            let entry_values: Vec<String> = (0..self.site.mirrors.len())
                .map(|i| i.to_string())
                .collect();
            prefs.push(Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("Preferred Mirror".to_owned()),
                summary: entries.get(idx).cloned(),
                visible: true,
                enabled: true,
                current_value: Some(idx.to_string()),
                default: Some("0".to_owned()),
                entries,
                entry_values,
            });
        }
        let current = self.is_short_title();
        prefs.push(Preference::SwitchPreference {
            key: Some(PREF_SHORT_TITLE.to_owned()),
            title: Some("Display Short Titles".to_owned()),
            summary: Some(if current {
                "Showing short Titles".to_owned()
            } else {
                "Showing Long Titles".to_owned()
            }),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        });
        prefs
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        if self.site.has_quirk(Quirk::FallbackImageFragment)
            && let Some((primary, rest)) = url.split_once("#fallback")
        {
            let first = self.net.send(Request::get(primary)).await?;
            if is_real_image_success(&first) {
                return Ok(first.into_fetched());
            }
            if let Ok(fallbacks) = serde_json::from_str::<Vec<String>>(rest) {
                for fallback in fallbacks {
                    let resp = self.net.send(Request::get(fallback)).await?;
                    if is_real_image_success(&resp) {
                        return Ok(resp.into_fetched());
                    }
                }
            }
            return Ok(first.success()?.into_fetched());
        }
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn is_real_image_success(resp: &Response) -> bool {
    if !(200..300).contains(&resp.code) {
        return false;
    }
    let prefix_len = resp.body.len().min(64);
    let head = String::from_utf8_lossy(resp.body.get(..prefix_len).unwrap_or(&resp.body));
    !head.to_ascii_lowercase().contains("<html")
}

enum PageListPlan {
    Done(Vec<Page>),
    FetchMore {
        initial: Vec<String>,
        pairs: Vec<(String, String)>,
        dummy: Vec<Page>,
    },
}

#[async_trait]
impl Source for GalleryAdults {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.site).0)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let has_mirrors = !self.site.mirrors.is_empty();
        if has_mirrors && position == 0 {
            if let PrefValue::Text(val) = value
                && let Ok(parsed) = val.parse::<usize>()
                && let Ok(mut guard) = self.mirror_idx.lock()
            {
                *guard = parsed.min(self.site.mirrors.len().saturating_sub(1));
            }
        } else if position == usize::from(has_mirrors)
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.short_title.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.base_url();
        let url = add_page_uri(&popular_manga_url(&base_url, &self.site), page, &self.site);
        let (doc, base, _) = self.get_doc(url).await?;
        if self.site.has_quirk(Quirk::HentaiFoxCsrf) {
            self.store_csrf(extract_csrf(&doc));
        }
        parse_popular_or_latest(&doc, &base, &self.site, self.is_short_title())
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base_url = self.base_url();
        let url = add_page_uri(&latest_updates_url(&base_url, &self.site), page, &self.site);
        let (doc, base, _) = self.get_doc(url).await?;
        parse_popular_or_latest(&doc, &base, &self.site, self.is_short_title())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base_url = self.base_url();
        let state = decode_search_state(&self.site, filters);
        if self.site.has_quirk(Quirk::HentaiFoxSidebar) {
            let orders = sort_orders(&self.site);
            if state.sort_state >= 2 && state.sort_state < orders.len() {
                let category = orders
                    .get(state.sort_state)
                    .ok_or_else(|| SourceError::Other("invalid orders index".to_owned()))?
                    .1;
                let req =
                    self.xhr_post(format!("{base_url}/{SIDEBAR_PATH}"), &[("type", category)]);
                let resp = self.net.send(req).await?.success()?;
                let doc = Html::parse_document(&resp.text());
                let base = doc_base_url(&doc, &resp.url)?;
                return parse_sidebar(&doc, &base);
            }
        }
        if query.parse::<i32>().is_ok() {
            return Ok(MangasPage {
                mangas: vec![self.get_manga_by_id(query).await?],
                has_next_page: false,
            });
        }
        if state.random {
            let (doc, base, _) = self.get_doc(format!("{base_url}/random/")).await?;
            return parse_random_entry(&doc, &base, &base_url, &self.site, self.is_short_title());
        }
        if state.favorite {
            return self.search_favorites(&base_url, page).await;
        }
        let url = if self.site.support_speechless && state.speechless {
            speechless_search_url(&base_url, &self.site, state.sort_state)
        } else if self.site.has_quirk(Quirk::NhentaiToSearch) {
            nhentaito_search_url(&base_url, &self.site, query, &state)
        } else if self.site.support_advanced_search && state.has_advanced() {
            advanced_search_url(&base_url, &self.site, &state)
        } else if self.site.use_intermediate_search {
            intermediate_search_url(&base_url, &self.site, query, &state)
        } else if !query.trim().is_empty() {
            basic_search_url(&base_url, &self.site, query, state.sort_state)
        } else if state.sort_state == 1 {
            latest_updates_url(&base_url, &self.site)
        } else {
            popular_manga_url(&base_url, &self.site)
        };
        let (doc, base, _) = self.get_doc(add_page_uri(&url, page, &self.site)).await?;
        parse_search(&doc, &base, &self.site, self.is_short_title())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_doc(self.manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, &base, &self.site, self.is_short_title())?;
        let chapters = parse_chapters(&doc, base.path(), &self.site, (self.now)())?;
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
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters.iter().map(|c| Some(self.chapter_url(c))).collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base_url = self.base_url();
        if self.site.has_quirk(Quirk::PageListHentaiClap) {
            let id = chapter
                .url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            let url = format!("{base_url}/{}/{id}/1/", self.site.page_uri);
            let (doc, base, _) = self.get_doc(url).await?;
            return parse_page_list_hentaiclap(&doc, &base, &base_url, &self.site);
        }
        if self.site.has_quirk(Quirk::PageListHentaiRox) {
            let id = chapter
                .url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            let url = format!("{base_url}/{}/{id}/1/", self.site.page_uri);
            let (doc, base, _) = self.get_doc(url).await?;
            return parse_page_list_hentairox(&doc, &base, &base_url, &self.site, id);
        }
        let plan = {
            let (doc, base, _) = self.get_doc(self.chapter_url(chapter)).await?;
            if self.site.has_quirk(Quirk::PageListCoverSiblingWebp) {
                PageListPlan::Done(parse_page_list_cover_sibling_webp(&doc, &base, &self.site)?)
            } else if let Some(pages) = parse_page_list_json(&doc, &base, &base_url, &self.site)? {
                PageListPlan::Done(pages)
            } else {
                self.plan_page_list_alt(&doc, &base, &base_url)?
            }
        };
        self.finish_page_list_plan(&base_url, plan).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, base, _) = self.get_doc(page.url.clone()).await?;
        parse_image_url(&doc, &base)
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

impl GalleryAdults {
    async fn search_favorites(&self, base_url: &str, page: i32) -> Result<MangasPage, SourceError> {
        if self.site.has_quirk(Quirk::FavoritesGet) {
            let url = add_page_uri(&format!("{base_url}/favorites/"), page, &self.site);
            let (doc, base, _) = self.get_doc(url).await?;
            return parse_search(&doc, &base, &self.site, self.is_short_title());
        }
        let page_str = page.to_string();
        let req = self.xhr_post(
            format!("{base_url}/{}", self.site.favorite_path),
            &[("page", page_str.as_str())],
        );
        let resp = self.net.send(req).await?.success()?;
        let doc = Html::parse_document(&resp.text());
        let base = doc_base_url(&doc, &resp.url)?;
        parse_search(&doc, &base, &self.site, self.is_short_title())
    }

    async fn finish_page_list_plan(
        &self,
        base_url: &str,
        plan: PageListPlan,
    ) -> Result<Vec<Page>, SourceError> {
        match plan {
            PageListPlan::Done(pages) => Ok(pages),
            PageListPlan::FetchMore {
                mut initial,
                pairs,
                dummy,
            } => {
                let refs: Vec<(&str, &str)> = pairs
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let req = self.xhr_post(format!("{base_url}/{}", self.site.pages_request), &refs);
                let resp = self.net.send(req).await?.success()?;
                let more_doc = Html::parse_document(&resp.text());
                let more_base = doc_base_url(&more_doc, &resp.url)?;
                let more_pages = parse_thumb_urls(&more_doc, &more_base, "a")?;
                if more_pages.is_empty() {
                    return Ok(dummy);
                }
                initial.extend(more_pages);
                Ok(thumb_urls_to_pages(&initial))
            }
        }
    }
}
