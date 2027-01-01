#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod html;
mod parse;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BrowsePayload, BrowseResponse};
use crate::filters::{SearchState, filters, unsupported_header};
use crate::html::{abs_url, doc_base_url, select_first};
use crate::parse::{
    image_page, image_urls, parse_chapters, parse_details, parse_mangas_page, redirect_target,
    script_containing, single_page_options,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.novelcool.com";
const APP_ID: &str = "202201290625004";
const APP_SECRET: &str = "c73a8590641781f203660afca1d37ada";
const PAGE_SIZE: usize = 20;
const PREF_API_SEARCH: &str = "pref_use_search_api";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const QUERY_ENCODED: &[u8] = b" !\"#$&'(),/:;<=>?@[]\\^`{|}~";

pub struct Novelcool {
    info: SourceInfo,
    base: String,
    lang: String,
    net: Net,
    _now: Clock,
    use_app_api: Mutex<bool>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl Novelcool {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let base = match lang {
            "en" => "https://www.novelcool.com".to_owned(),
            "pt-BR" => "https://br.novelcool.com".to_owned(),
            other => format!("https://{}.novelcool.com", other.to_lowercase()),
        };
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "NovelCool".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("NovelCool ({})", lang.to_uppercase()),
                base_url: Some(base.clone()),
                home_url: Some(base.clone()),
            },
            base,
            lang: lang.to_owned(),
            net,
            _now: now,
            use_app_api: Mutex::new(true),
            genres: Mutex::new(None),
        }
    }

    fn site_lang(&self) -> &str {
        if self.lang == "pt-BR" {
            "br"
        } else {
            &self.lang
        }
    }

    fn app_api(&self) -> bool {
        self.use_app_api.lock().map_or(true, |guard| *guard)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn send(&self, url: &str, referer: Option<&str>) -> Result<Response, SourceError> {
        let mut request = Request::get(html::request_url(url));
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        self.net.send(request).await?.success()
    }

    async fn document(&self, url: &str, referer: Option<&str>) -> Result<(Html, Url), SourceError> {
        let response = self.send(url, referer).await?;
        parse_response(&response)
    }

    async fn page_document(
        &self,
        url: &str,
        referer: Option<&str>,
    ) -> Result<(String, Url), SourceError> {
        let response = self.send(url, referer).await?;
        let body = response.text();
        let is_html = response
            .header("content-type")
            .is_some_and(|value| value.contains("text/html"));
        if is_html && let Some(next) = page_redirect(&body, &response.url)? {
            let next = self.send(next.as_str(), Some(&response.url)).await?;
            return text_document(&next);
        }
        Ok((body.clone(), html_base(&body, &response.url)?))
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn browse(
        &self,
        path: &str,
        page: i32,
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let page = page.to_string();
        let size = PAGE_SIZE.to_string();
        let payload = BrowsePayload {
            app_id: APP_ID,
            query,
            lang: self.site_lang(),
            kind: "manga",
            page,
            size,
            secret: APP_SECRET,
        };
        let body = serde_json::to_vec(&payload)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let request = Request::post(format!("{API_URL}{path}"), body)
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let browse: BrowseResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let has_next_page = browse
            .list
            .as_ref()
            .is_some_and(|list| list.len() == PAGE_SIZE);
        let mangas = browse
            .list
            .unwrap_or_default()
            .into_iter()
            .map(dto::MangaItem::into_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, _) = self
            .document(&format!("{}/search/", self.base), None)
            .await?;
        let root = doc.root_element();
        let genres = match select_first(root, ".category-list")? {
            Some(list) => html::select_all(list, ".category-id-item")?
                .into_iter()
                .map(|item| {
                    (
                        item.value().attr("title").unwrap_or_default().to_owned(),
                        item.value().attr("cate_id").unwrap_or_default().to_owned(),
                    )
                })
                .collect(),
            None => Vec::new(),
        };
        Ok(genres)
    }

    fn preference_list(&self) -> Vec<Preference> {
        let current = self.app_api();
        vec![Preference::SwitchPreference {
            key: Some(PREF_API_SEARCH.to_owned()),
            title: Some("Use App API for browse".to_owned()),
            summary: Some("Results may be more reliable".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: true,
        }]
    }

    fn search_url(&self, query: &str, page: i32, state: &SearchState) -> String {
        let mut pairs: Vec<(&str, String)> = vec![
            ("name", query.trim().to_owned()),
            ("author", state.author.clone()),
            ("completed_series", state.status.clone()),
            ("rate_star", state.rating.clone()),
        ];
        if state.genres_loaded {
            pairs.push(("category_id", category_list(&state.included)));
            pairs.push(("out_category_id", category_list(&state.excluded)));
        }
        pairs.push(("page", page.to_string()));
        let query_string = pairs
            .iter()
            .map(|(key, value)| format!("{}={}", query_component(key), query_component(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}/search?{query_string}", self.base)
    }
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "de" => 4_806_085_996_472_938_237,
        "en" => 7_570_101_320_206_504_111,
        "es" => 438_359_803_442_833_644,
        "fr" => 1_619_259_951_234_748_770,
        "it" => 1_430_309_870_605_719_983,
        "pt-BR" => 2_431_307_934_077_353_736,
        "ru" => 2_000_643_041_937_250_352,
        _ => 0,
    }
}

fn category_list(ids: &[String]) -> String {
    format!(",{}", ids.join(","))
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte <= 0x20 || byte >= 0x7f || QUERY_ENCODED.contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn parse_response(response: &Response) -> Result<(Html, Url), SourceError> {
    let doc = Html::parse_document(&response.text());
    let base = doc_base_url(&doc, &response.url)?;
    Ok((doc, base))
}

fn text_document(response: &Response) -> Result<(String, Url), SourceError> {
    let body = response.text();
    let base = html_base(&body, &response.url)?;
    Ok((body, base))
}

fn html_base(body: &str, response_url: &str) -> Result<Url, SourceError> {
    doc_base_url(&Html::parse_document(body), response_url)
}

fn page_redirect(body: &str, response_url: &str) -> Result<Option<Url>, SourceError> {
    let doc = Html::parse_document(body);
    let target = script_containing(&doc, "window.location.href")?
        .as_deref()
        .and_then(redirect_target);
    Ok(target.and_then(|target| {
        Url::parse(response_url)
            .and_then(|base| base.join(&target))
            .ok()
    }))
}

fn server_link(body: &str, base: &Url) -> Result<Option<String>, SourceError> {
    let doc = Html::parse_document(body);
    Ok(
        select_first(doc.root_element(), "a.vision-button")?
            .map(|link| abs_url(base, link, "href")),
    )
}

fn page_images(body: &str) -> Result<Vec<Page>, SourceError> {
    let doc = Html::parse_document(body);
    if let Some(script) = script_containing(&doc, "all_imgs_url")? {
        let images = image_urls(&script);
        if !images.is_empty() {
            return Ok(images
                .into_iter()
                .enumerate()
                .map(|(index, url)| image_page(index, url))
                .collect());
        }
    }
    single_page_options(&doc)
}

#[async_trait]
impl Source for Novelcool {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.app_api() {
            return Ok(vec![unsupported_header()]);
        }
        if let Some(genres) = self.cached_genres() {
            return Ok(filters(Some(&genres)));
        }
        if let Ok(genres) = self.load_genres().await
            && let Ok(mut guard) = self.genres.lock()
        {
            *guard = Some(genres);
        }
        let mut list = filters(None);
        list.push(Filter::Separator {
            name: String::new(),
        });
        list.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(list)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.use_app_api.lock()
        {
            *guard = enabled;
        }
        Ok(self.preference_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.app_api() {
            return self.browse("/elite/hot/", page, None).await;
        }
        let (doc, base) = self
            .document(&format!("{}/category/new_list.html", self.base), None)
            .await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if self.app_api() {
            return self.browse("/elite/latest/", page, None).await;
        }
        let (doc, base) = self
            .document(&format!("{}/category/latest.html", self.base), None)
            .await?;
        parse_mangas_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if self.app_api() {
            return self.browse("/book/search/", page, Some(query)).await;
        }
        let genres = self.cached_genres().unwrap_or_default();
        let state = SearchState::from_changes(filters, &genres);
        let (doc, base) = self
            .document(&self.search_url(query, page, &state), None)
            .await?;
        parse_mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .document(&format!("{}{}", self.base, manga.url), None)
            .await?;
        let details = parse_details(&manga.url, &doc, &base)?;
        let chapters = parse_chapters(&doc)?;
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{}{}", self.base, manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{}{}", self.base, chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (body, base) = self
            .page_document(&format!("{}{}", self.base, chapter.url), None)
            .await?;
        let server = server_link(&body, &base)?;
        let (body, _) = match server {
            Some(server_url) => self.page_document(&server_url, Some(base.as_str())).await?,
            None => (body, base),
        };
        page_images(&body)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, _) = self.document(&page.url, None).await?;
        Ok(select_first(doc.root_element(), ".mangaread-manga-pic")?
            .and_then(|img| img.value().attr("src").map(str::to_owned))
            .unwrap_or_default())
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
        let fetched = self.fetch(&url).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}
