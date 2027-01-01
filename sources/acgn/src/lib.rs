#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::cmp::Reverse;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, page_id, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.acgn.cc";
const SOURCE_ID: i64 = 4_112_040_754_654_708_363;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const FILTER_HEADER: &str = "搜尋文字時忽略篩選；分類優先於字母";
const CSE_CX: &str = "008124722090293425135:k7bx4juliog";
const CSE_CALLBACK: &str = "google.search.cse.api1";
const CSE_PAGE_SIZE: i32 = 20;
const SITE_UTC_OFFSET: i32 = 8 * 60 * 60;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

const LETTERS: [&str; 27] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z", "0-9",
];

static CSE_TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""cse_token":\s*"([^"]+)""#).ok());
static CSE_LIB_VERSION_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""cselibVersion":\s*"([^"]+)""#).ok());
static CSE_EXP_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""exp":\s*(\[[^\]]*])"#).ok());
static DATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d{4}-\d{2}-\d{2}").ok());

#[derive(Clone, Deserialize)]
struct CategoryDto {
    name: String,
    path: String,
}

#[derive(Clone)]
struct CseConfig {
    token: String,
    lib_version: String,
    exp: String,
}

#[derive(Deserialize)]
struct CseResultDto {
    cursor: Option<CseCursorDto>,
    #[serde(default)]
    results: Vec<CseItemDto>,
    error: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct CseCursorDto {
    #[serde(default)]
    pages: Vec<CsePageDto>,
}

#[derive(Deserialize)]
struct CsePageDto {
    start: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CseItemDto {
    unescaped_url: String,
    rich_snippet: Option<CseRichSnippetDto>,
}

#[derive(Deserialize)]
struct CseRichSnippetDto {
    metatags: Option<CseMetatagsDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CseMetatagsDto {
    og_title: Option<String>,
    og_image: Option<String>,
}

impl CseItemDto {
    fn to_smanga(&self, base_host: &str) -> Option<SManga> {
        let url = Url::parse(&self.unescaped_url).ok()?;
        if url.host_str() != Some(base_host) {
            return None;
        }
        let slug = page_id(url.as_str(), "manhua-")?;
        let metatags = self.rich_snippet.as_ref()?.metatags.as_ref()?;
        let title = metatags.og_title.as_deref()?;
        Some(SManga {
            url: slug,
            title: Some(strip_title(title)),
            thumbnail_url: metatags.og_image.clone(),
            ..SManga::default()
        })
    }
}

fn strip_title(og_title: &str) -> String {
    let after = og_title.split_once('《').map_or(og_title, |(_, rest)| rest);
    after
        .split_once('》')
        .map_or(after, |(head, _)| head)
        .to_owned()
}

pub struct Acgn {
    info: SourceInfo,
    net: Net,
    categories: Mutex<Option<Vec<CategoryDto>>>,
    cse_config: Mutex<Option<CseConfig>>,
    next_search_start: Mutex<Option<i32>>,
}

impl Acgn {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ACGN".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ACGN ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            categories: Mutex::new(None),
            cse_config: Mutex::new(None),
            next_search_start: Mutex::new(None),
        }
    }

    fn cached_categories(&self) -> Option<Vec<CategoryDto>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_categories(&self, categories: Vec<CategoryDto>) {
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories);
        }
    }

    fn cached_cse_config(&self) -> Option<CseConfig> {
        self.cse_config.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_cse_config(&self, config: CseConfig) {
        if let Ok(mut guard) = self.cse_config.lock() {
            *guard = Some(config);
        }
    }

    fn next_search_start(&self) -> Option<i32> {
        self.next_search_start.lock().ok().and_then(|guard| *guard)
    }

    fn store_next_search_start(&self, start: Option<i32>) {
        if let Ok(mut guard) = self.next_search_start.lock() {
            *guard = start;
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn load_categories(&self) -> Result<Vec<CategoryDto>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let selector = parse_selector("#hd a[href^='/cate-']")?;
        let mut categories: Vec<CategoryDto> = Vec::new();
        for link in doc.select(&selector) {
            let name = link
                .attr("title")
                .unwrap_or_default()
                .strip_suffix("漫畫")
                .unwrap_or_default()
                .to_owned();
            let url = abs_url(&base, link, "href");
            let Some(path) = Url::parse(&url).ok().and_then(|parsed| {
                parsed.path_segments().and_then(|mut segments| {
                    segments
                        .rfind(|segment| !segment.is_empty())
                        .map(str::to_owned)
                })
            }) else {
                continue;
            };
            if categories.iter().any(|category| category.path == path) {
                continue;
            }
            categories.push(CategoryDto { name, path });
        }
        self.store_categories(categories.clone());
        Ok(categories)
    }

    async fn ensure_categories(&self) -> Vec<CategoryDto> {
        if let Some(categories) = self.cached_categories() {
            return categories;
        }
        self.load_categories().await.unwrap_or_default()
    }

    async fn fetch_cse_config(&self) -> Result<CseConfig, SourceError> {
        let mut url = Url::parse("https://cse.google.com/cse.js")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("cx", CSE_CX);
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let script = response.text();
        let token = capture(&CSE_TOKEN_RE, &script)?;
        let lib_version = capture(&CSE_LIB_VERSION_RE, &script)?;
        let exp = capture(&CSE_EXP_RE, &script)?;
        let exp: Vec<String> =
            serde_json::from_str(&exp).map_err(|error| SourceError::Other(error.to_string()))?;
        let config = CseConfig {
            token,
            lib_version,
            exp: exp.join(","),
        };
        self.store_cse_config(config.clone());
        Ok(config)
    }

    fn cse_element_url(
        config: &CseConfig,
        query: &str,
        start: i32,
        search_page: &str,
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse("https://cse.google.com/cse/element/v1")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("rsz", "filtered_cse");
            pairs.append_pair("num", &CSE_PAGE_SIZE.to_string());
            pairs.append_pair("hl", "zh-TW");
            pairs.append_pair("source", "gcsc");
            if start > 0 {
                pairs.append_pair("start", &start.to_string());
            }
            pairs.append_pair("cselibv", &config.lib_version);
            pairs.append_pair("cx", CSE_CX);
            pairs.append_pair("q", query);
            pairs.append_pair("safe", "off");
            pairs.append_pair("cse_tok", &config.token);
            pairs.append_pair("sort", "");
            pairs.append_pair("exp", &config.exp);
            pairs.append_pair("callback", CSE_CALLBACK);
            pairs.append_pair("rurl", search_page);
        }
        Ok(url)
    }

    async fn search_site(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let search_page = format!(
            "{BASE_URL}/searchcse?{}",
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("q", query)
                .finish()
        );
        let config = if page > 1 {
            match self.cached_cse_config() {
                Some(config) => config,
                None => self.fetch_cse_config().await?,
            }
        } else {
            self.fetch_cse_config().await?
        };
        let mut start = if page == 1 {
            0
        } else {
            self.next_search_start()
                .unwrap_or((page - 1) * CSE_PAGE_SIZE)
        };
        let base_host = Url::parse(BASE_URL)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        loop {
            let url = Self::cse_element_url(&config, query, start, &search_page)?;
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let result: CseResultDto = serde_json::from_str(&extract_cse_json(&response.text()))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            if result.error.is_some() {
                return Err(SourceError::Other(
                    "Google search refused the request, search again".to_owned(),
                ));
            }
            let mut mangas: Vec<SManga> = Vec::new();
            for item in &result.results {
                if let Some(manga) = item.to_smanga(&base_host)
                    && !mangas.iter().any(|seen| seen.url == manga.url)
                {
                    mangas.push(manga);
                }
            }
            let cursor = result
                .cursor
                .ok_or_else(|| SourceError::Other("missing search cursor".to_owned()))?;
            let next = cursor
                .pages
                .iter()
                .filter_map(|entry| entry.start.parse::<i32>().ok())
                .filter(|next| *next > start)
                .min();
            if !mangas.is_empty() || next.is_none() {
                self.store_next_search_start(next);
                return Ok(MangasPage {
                    mangas,
                    has_next_page: next.is_some(),
                });
            }
            start = next.unwrap_or(start);
        }
    }

    fn list_url(path: &str, page: i32) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot push path".to_owned()))?
            .push(path);
        url.query_pairs_mut().append_pair("page", &page.to_string());
        Ok(url)
    }

    async fn fetch_list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(path, page)?;
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let block_selector = parse_selector("#display .content_block")?;
        let link_selector = parse_selector(".list_r h2 a")?;
        let thumb_selector = parse_selector("img.thumb")?;
        let next_selector = parse_selector(".pager a[rel=next]")?;
        let mut mangas = Vec::new();
        for element in doc.select(&block_selector) {
            let link = element
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            let url = page_id(&abs_url(&base, link, "href"), "manhua-")
                .ok_or_else(|| SourceError::Other("missing manga id".to_owned()))?;
            let title = link
                .attr("title")
                .filter(|title| !title.trim().is_empty())
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            let thumbnail_url = element
                .select(&thumb_selector)
                .next()
                .map(|img| abs_url(&base, img, "src"));
            mangas.push(SManga {
                url,
                title: Some(title.to_owned()),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    async fn fetch_popular(&self) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let item_selector = parse_selector(".tabs-panel li")?;
        let link_selector = parse_selector("div > a")?;
        let img_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for element in doc.select(&item_selector) {
            let link = element
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            let url = page_id(&abs_url(&base, link, "href"), "manhua-")
                .ok_or_else(|| SourceError::Other("missing manga id".to_owned()))?;
            let title = link
                .attr("title")
                .filter(|title| !title.trim().is_empty())
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            let thumbnail_url = element
                .select(&img_selector)
                .next()
                .map(|img| abs_url(&base, img, "src"));
            mangas.push(SManga {
                url,
                title: Some(title.to_owned()),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manhua-{}.htm", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/view-{}.htm", chapter.url)
    }

    fn parse_details(doc: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
        let title_selector = parse_selector(".list_navbox h3 a[href*='/manhua-']")?;
        let title = doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| {
                SourceError::Other("This series was removed from the site".to_owned())
            })?;
        let author = match field(doc, "漫畫作者") {
            Some(span) => {
                let selector = parse_selector("a")?;
                let joined = span
                    .select(&selector)
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(", ");
                (!joined.is_empty()).then_some(joined)
            }
            None => None,
        };
        let status = match field(doc, "漫畫狀態").map(jsoup_text).as_deref() {
            Some("連載中") => ONGOING,
            Some("已完結") => COMPLETED,
            _ => 0,
        };
        let mut genre: Vec<String> = Vec::new();
        if let Some(kind) = field(doc, "漫畫類型")
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
        {
            genre.push(kind);
        }
        if let Some(span) = field(doc, "漫畫分類") {
            let selector = parse_selector("a")?;
            genre.extend(span.select(&selector).map(jsoup_text));
        }
        if let Some(tags) = field(doc, "漫畫標籤").map(jsoup_text) {
            genre.extend(
                tags.split(',')
                    .map(|tag| tag.trim().to_owned())
                    .filter(|tag| !tag.is_empty()),
            );
        }
        let mut unique: Vec<String> = Vec::new();
        for name in genre {
            if !unique.contains(&name) {
                unique.push(name);
            }
        }
        let genre = (!unique.is_empty()).then(|| unique.join(", "));
        let description_selector = parse_selector(".gameshows dd")?;
        let description = doc
            .select(&description_selector)
            .next_back()
            .map(jsoup_text)
            .and_then(|text| synopsis(&text, &title));
        let cover_selector = parse_selector(".gameshows img")?;
        let thumbnail_url = doc
            .select(&cover_selector)
            .next()
            .map(|img| abs_url(base, img, "src"));
        Ok(SManga {
            url: slug.to_owned(),
            title: Some(title),
            author,
            description,
            genre,
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(
        doc: &Html,
        base: &Url,
        latest_id: Option<&str>,
        latest_date: Option<&str>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let selector = parse_selector("#comic_chapter li a")?;
        let mut chapters = Vec::new();
        for link in doc.select(&selector) {
            let url = page_id(&abs_url(base, link, "href"), "view-")
                .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
            let date_upload = if latest_id == Some(url.as_str()) {
                latest_date.map_or(0, parse_taipei_date)
            } else {
                0
            };
            chapters.push(SChapter {
                url,
                name: jsoup_text(link),
                chapter_number: -1.0,
                scanlator: None,
                date_upload,
                memo: Map::new(),
                ..Default::default()
            });
        }
        chapters.sort_by_key(|chapter| Reverse(chapter.url.parse::<i64>().unwrap_or(0)));
        Ok(chapters)
    }

    fn build_filters(categories: &[CategoryDto]) -> Vec<Filter> {
        let mut filters = vec![Filter::Header {
            name: FILTER_HEADER.to_owned(),
        }];
        if !categories.is_empty() {
            let mut values = vec!["全部".to_owned()];
            values.extend(categories.iter().map(|category| category.name.clone()));
            filters.push(Filter::Select {
                name: "分類".to_owned(),
                values,
                default: 0,
            });
        }
        let mut letters = vec!["全部".to_owned()];
        letters.extend(LETTERS.iter().map(|letter| (*letter).to_owned()));
        filters.push(Filter::Select {
            name: "字母".to_owned(),
            values: letters,
            default: 0,
        });
        filters
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn field<'a>(doc: &'a Html, label: &str) -> Option<ElementRef<'a>> {
    let selector = parse_selector(".load01_r li.mss").ok()?;
    let span_selector = parse_selector("span").ok()?;
    doc.select(&selector)
        .find(|element| own_text(*element).starts_with(label))
        .and_then(|element| element.select(&span_selector).next())
}

fn capture(regex: &LazyLock<Option<Regex>>, haystack: &str) -> Result<String, SourceError> {
    regex
        .as_ref()
        .and_then(|regex| regex.captures(haystack))
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned())
        .ok_or_else(|| SourceError::Other("unexpected Google search script".to_owned()))
}

fn extract_cse_json(body: &str) -> String {
    let after = body
        .split_once(&format!("{CSE_CALLBACK}("))
        .map_or(body, |(_, rest)| rest);
    after
        .rsplit_once(')')
        .map_or(after, |(head, _)| head)
        .to_owned()
}

fn synopsis(text: &str, title: &str) -> Option<String> {
    let text = text.trim_start_matches('　').to_owned();
    let text = match text.strip_prefix(&format!("{title}漫畫")) {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    let text = text.trim_start_matches([' ', '，']).to_owned();
    (!text.is_empty()).then_some(text)
}

fn parse_taipei_date(raw: &str) -> i64 {
    let offset = FixedOffset::east_opt(SITE_UTC_OFFSET);
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| offset?.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn selected(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn category_path(categories: &[CategoryDto], filters: &[FilterChange]) -> Option<String> {
    let state = selected(filters, 1)?;
    state
        .checked_sub(1)
        .and_then(|index| categories.get(index))
        .map(|category| category.path.clone())
}

fn letter_path(filters: &[FilterChange], offset: bool) -> Option<String> {
    let position = if offset { 2 } else { 1 };
    let state = selected(filters, position)?;
    LETTERS
        .get(state.checked_sub(1)?)
        .map(|letter| format!("pinyin-{}.htm", letter.to_lowercase()))
}

#[async_trait]
impl Source for Acgn {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.cached_categories();
        let mut filters = Self::build_filters(cached.as_deref().unwrap_or_default());
        if cached.is_none() {
            let _preload = self.load_categories().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        Ok(filters)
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_popular().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self.search_site(page, query).await;
        }
        let categories = if filters.iter().any(|change| change.select_state.is_some()) {
            self.ensure_categories().await
        } else {
            Vec::new()
        };
        let path = category_path(&categories, filters)
            .or_else(|| letter_path(filters, !categories.is_empty()));
        match path {
            Some(path) => self.fetch_list(&path, page).await,
            None => self.fetch_popular().await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = Self::parse_details(&doc, &base, &manga.url)?;
        let latest = field(&doc, "最新收錄");
        let latest_id = latest
            .and_then(|span| {
                parse_selector("a")
                    .ok()
                    .and_then(|selector| span.select(&selector).next())
            })
            .map(|link| abs_url(&base, link, "href"))
            .and_then(|url| page_id(&url, "view-"));
        let latest_date = latest.map(jsoup_text).and_then(|text| {
            DATE_RE
                .as_ref()
                .and_then(|regex| regex.find(&text))
                .map(|found| found.as_str().to_owned())
        });
        let chapters =
            Self::parse_chapters(&doc, &base, latest_id.as_deref(), latest_date.as_deref())?;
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
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let selector = parse_selector("#pic_list .pic[_src]")?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "_src")),
                music_key: None,
            })
            .collect())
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
        let url = self.image_url(page).await?;
        let fetched = self.image(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_drop_the_brackets() {
        assert_eq!(
            strip_title("《Love your Life》在線漫畫 - 動漫戲說(ACGN.cc)"),
            "Love your Life"
        );
        assert_eq!(strip_title("plain"), "plain");
    }

    #[test]
    fn page_ids_only_match_the_wanted_prefix() {
        assert_eq!(
            page_id("https://comic.acgn.cc/manhua-love-youlife.htm", "manhua-"),
            Some("love-youlife".to_owned())
        );
        assert_eq!(
            page_id("https://comic.acgn.cc/view-123.htm", "view-"),
            Some("123".to_owned())
        );
        assert_eq!(
            page_id("https://comic.acgn.cc/cate-18.htm", "manhua-"),
            None
        );
    }

    #[test]
    fn cse_bodies_are_unwrapped() {
        let body = "/*O_o*/\ngoogle.search.cse.api1({\"cursor\":{\"pages\":[]},\"results\":[]});\n";
        assert_eq!(
            extract_cse_json(body),
            "{\"cursor\":{\"pages\":[]},\"results\":[]}"
        );
    }

    #[test]
    fn taipei_dates_start_at_midnight() {
        assert_eq!(parse_taipei_date("2023-01-19"), 1_674_057_600_000);
        assert_eq!(parse_taipei_date("nope"), 0);
    }

    #[test]
    fn list_urls_put_the_page_in_the_query() {
        assert_eq!(
            Acgn::list_url("cate-18.htm", 1).unwrap().as_str(),
            "https://comic.acgn.cc/cate-18.htm?page=1"
        );
        assert_eq!(
            Acgn::list_url("pinyin-a.htm", 3).unwrap().as_str(),
            "https://comic.acgn.cc/pinyin-a.htm?page=3"
        );
    }

    #[test]
    fn letter_filters_resolve_their_pinyin_path() {
        let filters = vec![FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(
            letter_path(&filters, false),
            Some("pinyin-a.htm".to_owned())
        );
        assert_eq!(letter_path(&filters, true), None);
        let filters = vec![FilterChange {
            position: 2,
            select_state: Some(27),
            ..FilterChange::default()
        }];
        assert_eq!(
            letter_path(&filters, true),
            Some("pinyin-0-9.htm".to_owned())
        );
    }

    #[test]
    fn category_filters_skip_the_all_entry() {
        let categories = vec![
            CategoryDto {
                name: "耽美".to_owned(),
                path: "cate-18.htm".to_owned(),
            },
            CategoryDto {
                name: "熱血".to_owned(),
                path: "cate-19.htm".to_owned(),
            },
        ];
        let filters = vec![FilterChange {
            position: 1,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(
            category_path(&categories, &filters),
            Some("cate-19.htm".to_owned())
        );
        let all = vec![FilterChange {
            position: 1,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(category_path(&categories, &all), None);
    }

    #[test]
    fn synopses_drop_the_leading_title() {
        assert_eq!(
            synopsis("　　《Love》漫畫 ，A story", "《Love》").as_deref(),
            Some("A story")
        );
        assert_eq!(synopsis("　　", "x"), None);
    }

    #[test]
    fn cse_element_urls_keep_the_parameter_order() {
        let config = CseConfig {
            token: "TOKEN:123".to_owned(),
            lib_version: "abc".to_owned(),
            exp: "cc,apo".to_owned(),
        };
        let url =
            Acgn::cse_element_url(&config, "love", 0, "https://comic.acgn.cc/searchcse?q=love")
                .unwrap();
        assert_eq!(
            url.as_str(),
            "https://cse.google.com/cse/element/v1?rsz=filtered_cse&num=20&hl=zh-TW&source=gcsc&cselibv=abc&cx=008124722090293425135%3Ak7bx4juliog&q=love&safe=off&cse_tok=TOKEN%3A123&sort=&exp=cc%2Capo&callback=google.search.cse.api1&rurl=https%3A%2F%2Fcomic.acgn.cc%2Fsearchcse%3Fq%3Dlove"
        );
    }
}
