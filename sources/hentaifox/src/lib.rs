mod date;
mod html;
mod parse;

use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::html::doc_base_url;
use crate::parse::{
    extract_csrf, input_id_value, parse_chapters, parse_image_url, parse_manga_details,
    parse_page_list_dummy, parse_page_list_json, parse_popular_or_latest, parse_random_entry,
    parse_search, parse_sidebar, parse_thumb_urls, thumb_urls_to_pages,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaifox.com";
const SIDEBAR_PATH: &str = "includes/sidebar.php";
const FAVORITE_PATH: &str = "includes/user_favs.php";
const PAGES_REQUEST: &str = "includes/thumbs_loader.php";
const PREF_SHORT_TITLE: &str = "pref_short_title";

static SPECIAL_CHARS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"[^a-zA-Z0-9"]+([a-zA-Z0-9"])"#).ok());

const SORT_ORDERS: &[(&str, &str)] = &[
    ("Popular", "pp"),
    ("Latest", "lt"),
    ("Top Rated", "top_rated"),
    ("Most Faved", "top_faved"),
    ("Most Fapped", "top_fapped"),
    ("Most Downloaded", "top_downloaded"),
];

pub struct HentaiFox {
    info: SourceInfo,
    manga_lang: &'static str,
    lang_code: Option<&'static str>,
    net: Net,
    now: Clock,
    csrf_token: Mutex<Option<String>>,
    short_title: Mutex<bool>,
}

impl HentaiFox {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let (id, manga_lang, lang_code) = match lang {
            "en" => (7_945_033_982_379_409_892, "english", Some("1")),
            "ja" => (8_640_201_438_684_762_638, "japanese", Some("5")),
            "zh" => (3_252_050_349_835_097_844, "chinese", Some("6")),
            "ko" => (2_146_024_794_445_748_144, "korean", Some("11")),
            _ => (2_697_587_119_837_846_427, "", None),
        };
        let supports_latest = !manga_lang.is_empty();
        let display_name = format!("HentaiFox ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id,
                name: "HentaiFox".to_owned(),
                lang: lang.to_owned(),
                supports_latest,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            manga_lang,
            lang_code,
            net,
            now,
            csrf_token: Mutex::new(None),
            short_title: Mutex::new(false),
        }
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
        if let Ok(guard) = self.csrf_token.lock()
            && let Some(token) = guard.as_deref()
        {
            req = req.header("X-Csrf-Token", token);
        }
        req
    }

    fn popular_manga_url(&self) -> String {
        let mut url = format!("{BASE_URL}/");
        if !self.manga_lang.is_empty() {
            url.push_str("language/");
            url.push_str(self.manga_lang);
            url.push('/');
        }
        if self.info.supports_latest {
            url.push_str("popular");
        }
        url
    }

    fn latest_updates_url(&self) -> String {
        let mut url = format!("{BASE_URL}/");
        if !self.manga_lang.is_empty() {
            url.push_str("language/");
            url.push_str(self.manga_lang);
        }
        url
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        if !chapter.url.starts_with("http") {
            return format!("{BASE_URL}{}", chapter.url);
        }
        let before_hash = chapter.url.split('#').next().unwrap_or(&chapter.url);
        let id = before_hash
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        format!("{BASE_URL}/gallery/{id}/")
    }

    async fn get_doc(&self, url: String) -> Result<(Html, url::Url, Response), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn get_manga_by_id(&self, id: &str) -> Result<SManga, SourceError> {
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}/gallery/{id}")).await?;
        let mut manga = parse_manga_details(&doc, &base, &self.info.lang, self.is_short_title())?;
        manga.url = format!("/gallery/{id}/");
        Ok(manga)
    }

    fn plan_page_list_alt(doc: &Html, base: &url::Url) -> Result<PageListPlan, SourceError> {
        let total_pages = input_id_value(doc, "load_pages")?;
        let pages = parse_thumb_urls(doc, base, ".gallery_thumb a")?;
        if let Ok(total) = total_pages.trim().parse::<usize>()
            && total > pages.len()
        {
            let token = extract_csrf(doc).unwrap_or_default();
            let server_num = input_id_value(doc, "load_server")?;
            let gallery_id = input_id_value(doc, "gallery_id")?;
            let load_id = input_id_value(doc, "load_id")?;
            let load_dir = input_id_value(doc, "load_dir")?;
            let visible = pages.len().to_string();
            let mut pairs = vec![
                ("u_id".to_owned(), gallery_id),
                ("g_id".to_owned(), load_id),
                ("img_dir".to_owned(), load_dir),
                ("visible_pages".to_owned(), visible),
                ("total_pages".to_owned(), total_pages),
                ("type".to_owned(), "2".to_owned()),
            ];
            if !token.trim().is_empty() {
                pairs.push(("_token".to_owned(), token));
            }
            if !server_num.trim().is_empty() {
                pairs.push(("server".to_owned(), server_num));
            }
            let dummy = parse_page_list_dummy(doc, base, BASE_URL)?;
            return Ok(PageListPlan::FetchMore {
                initial: pages,
                pairs,
                dummy,
            });
        }
        Ok(PageListPlan::Done(thumb_urls_to_pages(&pages)))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.is_short_title();
        vec![Preference::SwitchPreference {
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

enum PageListPlan {
    Done(Vec<Page>),
    FetchMore {
        initial: Vec<String>,
        pairs: Vec<(String, String)>,
        dummy: Vec<Page>,
    },
}

#[must_use]
pub fn sources(net: &Net) -> Vec<HentaiFox> {
    let clock: Clock = Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    });
    ["en", "ja", "zh", "ko", "all"]
        .into_iter()
        .map(|lang| HentaiFox::new(lang, net.clone(), Arc::clone(&clock)))
        .collect()
}

fn add_page_uri(url: &str, page: i32) -> String {
    if url.contains('?') {
        format!("{url}&page={page}")
    } else {
        format!("{url}/pag/{page}/")
    }
}

fn build_query_string(query: &str, manga_lang: &str) -> String {
    [query, manga_lang]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .map(|item| {
            let trimmed = item.trim();
            SPECIAL_CHARS_RE.as_ref().map_or_else(
                || trimmed.to_owned(),
                |re| re.replace_all(trimmed, "+$1").into_owned(),
            )
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn basic_search_url(query: &str, manga_lang: &str, sort_state: usize) -> String {
    let q = build_query_string(query, manga_lang).replace('"', "%22");
    let mut url = format!("{BASE_URL}/search/?q={q}");
    if sort_state == 0 {
        url.push_str("&sort=popular");
    }
    url
}

#[async_trait]
impl Source for HentaiFox {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "HINT: Use double quote (\") for exact match".to_owned(),
            },
            Filter::Select {
                name: "Sort By".to_owned(),
                values: SORT_ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::CheckBox {
                name: "Show favorites only (login via WebView)".to_owned(),
                default: false,
            },
            Filter::CheckBox {
                name: "Random manga".to_owned(),
                default: false,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ])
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
            && let PrefValue::Bool(val) = value
            && let Ok(mut guard) = self.short_title.lock()
        {
            *guard = val;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = add_page_uri(&self.popular_manga_url(), page);
        let (doc, base, _) = self.get_doc(url).await?;
        self.store_csrf(extract_csrf(&doc));
        parse_popular_or_latest(&doc, &base, self.is_short_title())
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = add_page_uri(&self.latest_updates_url(), page);
        let (doc, base, _) = self.get_doc(url).await?;
        parse_popular_or_latest(&doc, &base, self.is_short_title())
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut sort_state: usize = 0;
        let mut favorite = false;
        let mut random = false;
        for change in filters {
            match change.position {
                1 => {
                    if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                        sort_state = idx;
                    }
                }
                3 => {
                    if let Some(val) = change.check_box_state {
                        favorite = val;
                    }
                }
                4 => {
                    if let Some(val) = change.check_box_state {
                        random = val;
                    }
                }
                _ => {}
            }
        }
        if sort_state >= 2 && sort_state < SORT_ORDERS.len() {
            let category = SORT_ORDERS
                .get(sort_state)
                .ok_or_else(|| SourceError::Other("invalid SORT_ORDERS index".to_owned()))?
                .1;
            let req = self.xhr_post(format!("{BASE_URL}/{SIDEBAR_PATH}"), &[("type", category)]);
            let resp = self.net.send(req).await?.success()?;
            let doc = Html::parse_document(&resp.text());
            let base = doc_base_url(&doc, &resp.url)?;
            return parse_sidebar(&doc, &base);
        }
        if query.parse::<i32>().is_ok() {
            return Ok(MangasPage {
                mangas: vec![self.get_manga_by_id(query).await?],
                has_next_page: false,
            });
        }
        if random {
            let (doc, base, _) = self.get_doc(format!("{BASE_URL}/random/")).await?;
            return parse_random_entry(&doc, &base, BASE_URL, self.is_short_title());
        }
        if favorite {
            let page_str = page.to_string();
            let req = self.xhr_post(
                format!("{BASE_URL}/{FAVORITE_PATH}"),
                &[("page", page_str.as_str())],
            );
            let resp = self.net.send(req).await?.success()?;
            let doc = Html::parse_document(&resp.text());
            let base = doc_base_url(&doc, &resp.url)?;
            return parse_search(
                &doc,
                &base,
                self.manga_lang,
                self.lang_code,
                self.is_short_title(),
            );
        }
        let url = if !query.trim().is_empty() {
            basic_search_url(query, self.manga_lang, sort_state)
        } else if sort_state == 1 {
            self.latest_updates_url()
        } else {
            self.popular_manga_url()
        };
        let (doc, base, _) = self.get_doc(add_page_uri(&url, page)).await?;
        parse_search(
            &doc,
            &base,
            self.manga_lang,
            self.lang_code,
            self.is_short_title(),
        )
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_doc(Self::manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, &base, &self.info.lang, self.is_short_title())?;
        let chapters = parse_chapters(&doc, base.path(), (self.now)())?;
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
            .map(|c| Some(Self::chapter_url(c)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let plan = {
            let (doc, base, _) = self.get_doc(Self::chapter_url(chapter)).await?;
            if let Some(pages) = parse_page_list_json(&doc, &base, BASE_URL)? {
                PageListPlan::Done(pages)
            } else {
                Self::plan_page_list_alt(&doc, &base)?
            }
        };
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
                let req = self.xhr_post(format!("{BASE_URL}/{PAGES_REQUEST}"), &refs);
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
