mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::LazyLock;

use aes::Aes128;
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, own_text, parse_selector, strip_domain};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manwame.com";
const SOURCE_ID: i64 = 3_063_699_099_268_303_956;
const RANKING_PREFIX: &str = "ranking/type";
const PARAMS_KEY: &[u8] = b"5V&RoR%Jf@pJPydF";
const SHANGHAI_OFFSET_MS: i64 = 8 * 60 * 60 * 1000;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const LICENSED: i32 = 3;

const AREAS: &[(&str, &str)] = &[
    ("全部", ""),
    ("国内", "guonei"),
    ("日本", "riben"),
    ("韩国", "hanguo"),
];
const STATES: &[(&str, &str)] = &[("全部", ""), ("连载", "lianzai"), ("完结", "wanjie")];
const ORDERS: &[(&str, &str); 6] = &[
    ("热门人气", "views"),
    ("更新时间", "update"),
    ("今日排行", "ranking/type/today"),
    ("本周排行", "ranking/type/week"),
    ("本月排行", "ranking/type/month"),
    ("收藏排行", "ranking/type/collects"),
];

static PARAMS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"params = '([^']+)'").ok());

pub struct Manwame {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

#[derive(Deserialize)]
struct Listing {
    has_more: bool,
    rows: Vec<Comic>,
}

#[derive(Deserialize)]
struct Comic {
    url: String,
    name: String,
    image: String,
    author: String,
    state: i32,
    #[serde(rename = "theme_array")]
    themes: Vec<Theme>,
}

#[derive(Deserialize)]
struct Theme {
    name: String,
}

#[derive(Deserialize)]
struct ChapterData {
    #[serde(rename = "chapter_images")]
    images: Vec<String>,
}

struct SearchState {
    area: String,
    state: String,
    order: String,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            area: String::new(),
            state: String::new(),
            order: ORDERS[0].1.to_owned(),
        }
    }
}

fn missing(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn okhttp_encode(input: &str) -> String {
    const EXCLUDED: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '=', '+', '%'];
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = char::from(*byte);
        if ch.is_ascii_graphic() && !EXCLUDED.contains(&ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn option_pairs(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "文字搜索时忽略以下筛选，排行榜忽略其他筛选".to_owned(),
        },
        Filter::Select {
            name: "地区".to_owned(),
            values: option_pairs(AREAS),
            default: 0,
        },
        Filter::Select {
            name: "进度".to_owned(),
            values: option_pairs(STATES),
            default: 0,
        },
        Filter::Select {
            name: "排序".to_owned(),
            values: option_pairs(ORDERS),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

fn selected(options: &[(&str, &str)], changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| options.get(index))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn non_empty(value: String) -> Option<String> {
    Some(value).filter(|value| !value.is_empty())
}

fn search_state(changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState::default();
    if let Some(area) = non_empty(selected(AREAS, changes, 1)) {
        state.area = area;
    }
    if let Some(status) = non_empty(selected(STATES, changes, 2)) {
        state.state = status;
    }
    if let Some(order) = non_empty(selected(ORDERS, changes, 3)) {
        state.order = order;
    }
    state
}

fn category_url(state: &SearchState, page: i32) -> String {
    let mut url = format!("{BASE_URL}/category");
    for (key, value) in [
        ("area", state.area.as_str()),
        ("state", state.state.as_str()),
        ("order", state.order.as_str()),
    ] {
        if value.is_empty() {
            continue;
        }
        url.push('/');
        url.push_str(key);
        url.push('/');
        url.push_str(value);
    }
    let _formatted = write!(url, "/page/{page}?format=json");
    url
}

fn search_url(query: &str, page: i32) -> String {
    format!(
        "{BASE_URL}/search?q={}&format=json&page={page}",
        okhttp_encode(query.trim())
    )
}

fn comic_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = element
        .select(&parse_selector("h3 a")?)
        .next()
        .ok_or_else(|| missing("missing h3 a"))?;
    let thumbnail_url = element
        .select(&parse_selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn ranking_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let selector = parse_selector(".rank-line .manga-line")?;
    let mut seen: Vec<String> = Vec::new();
    let mut mangas = Vec::new();
    for element in doc.select(&selector) {
        let manga = comic_from_element(element, base)?;
        if seen.contains(&manga.url) {
            continue;
        }
        seen.push(manga.url.clone());
        mangas.push(manga);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn comic_status(state: i32) -> i32 {
    match state {
        1 => ONGOING,
        2 => COMPLETED,
        _ => 0,
    }
}

fn listing_page(listing: Listing) -> MangasPage {
    let mangas = listing
        .rows
        .into_iter()
        .map(|comic| {
            let genre = comic
                .themes
                .iter()
                .map(|theme| theme.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            SManga {
                url: comic.url,
                title: Some(comic.name),
                thumbnail_url: if comic.image.is_empty() {
                    None
                } else {
                    Some(comic.image)
                },
                author: Some(comic.author).filter(|author| !author.is_empty() && author != "未知"),
                genre: Some(genre).filter(|genre| !genre.is_empty()),
                status: comic_status(comic.state),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            }
        })
        .collect();
    MangasPage {
        mangas,
        has_next_page: listing.has_more,
    }
}

fn info_value(element: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let prefix = format!("{label}：");
    for paragraph in element.select(&parse_selector("p")?) {
        if !own_text(paragraph).starts_with(&prefix) {
            continue;
        }
        let text = jsoup_text(paragraph);
        let value = text
            .split_once('：')
            .map_or_else(String::new, |(_, rest)| rest.to_owned());
        return Ok(Some(value).filter(|value| !value.is_empty()));
    }
    Ok(None)
}

fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let profile = doc
        .select(&parse_selector(".comic-profile")?)
        .next()
        .ok_or_else(|| missing("missing .comic-profile"))?;
    let title = profile
        .select(&parse_selector("h1")?)
        .next()
        .ok_or_else(|| missing("missing h1"))?;
    let thumbnail_url = profile
        .select(&parse_selector(".profile-cover img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let author = info_value(profile, "作者")?.filter(|author| author != "未知");
    let mut genres: Vec<String> = Vec::new();
    if let Some(area) = info_value(profile, "地区")? {
        genres.push(area);
    }
    genres.extend(doc.select(&parse_selector(".tag-strip a")?).map(jsoup_text));
    let genre = genres.join(", ");
    let status = match info_value(profile, "状态")?.as_deref() {
        Some("连载中") => ONGOING,
        Some("已完结") => COMPLETED,
        Some("已下架") => LICENSED,
        _ => 0,
    };
    let description = doc
        .select(&parse_selector(".intro-text")?)
        .next()
        .map(|intro| element_to_markdown(intro, base))
        .filter(|text| !text.is_empty());
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url,
        author,
        genre: Some(genre).filter(|genre| !genre.is_empty()),
        status,
        description,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_update_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M").map_or(0, |datetime| {
        datetime.and_utc().timestamp_millis() - SHANGHAI_OFFSET_MS
    })
}

fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let profile = doc
        .select(&parse_selector(".comic-profile")?)
        .next()
        .ok_or_else(|| missing("missing .comic-profile"))?;
    let updated = parse_update_date(info_value(profile, "更新")?.as_deref());
    let selector = parse_selector("[data-chapter-list] a")?;
    let mut elements: Vec<ElementRef> = doc.select(&selector).collect();
    elements.reverse();
    Ok(elements
        .into_iter()
        .enumerate()
        .map(|(index, element)| SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name: jsoup_text(element),
            date_upload: if index == 0 { updated } else { 0 },
            ..SChapter::default()
        })
        .collect())
}

fn decode_params(html: &str) -> Result<String, SourceError> {
    let captured = PARAMS_RE
        .as_ref()
        .and_then(|re| re.captures(html))
        .and_then(|captures| captures.get(1))
        .map(|group| group.as_str())
        .ok_or_else(|| missing("missing params"))?;
    let literal = format!("\"{captured}\"");
    serde_json::from_str::<String>(&literal).map_err(|error| SourceError::Other(error.to_string()))
}

fn decrypt_chapter_data(encoded: &str) -> Result<ChapterData, SourceError> {
    let cleaned: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
    let params = STANDARD
        .decode(cleaned)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    if params.len() <= 16 {
        return Err(missing("params too short"));
    }
    let (iv, payload) = params.split_at(16);
    let mut buffer = payload.to_vec();
    let cipher = cbc::Decryptor::<Aes128>::new_from_slices(PARAMS_KEY, iv)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let decoded = cipher
        .decrypt_padded::<Pkcs7>(&mut buffer)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let text = String::from_utf8(decoded.to_vec())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))
}

impl Manwame {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manwame".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manwame ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn listing(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let listing: Listing = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(listing_page(listing))
    }

    async fn ordered_listing(&self, page: i32, order: &str) -> Result<MangasPage, SourceError> {
        let state = SearchState {
            order: order.to_owned(),
            ..SearchState::default()
        };
        self.listing(&category_url(&state, page)).await
    }
}

#[async_trait]
impl Source for Manwame {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.ordered_listing(page, ORDERS[0].1).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.ordered_listing(page, ORDERS[1].1).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = search_state(filters);
        if !query.trim().is_empty() {
            return self.listing(&search_url(query, page)).await;
        }
        if state.order.starts_with(RANKING_PREFIX) {
            let (doc, base) = self.get_doc(&format!("{BASE_URL}/{}", state.order)).await?;
            return ranking_page(&doc, &base);
        }
        self.listing(&category_url(&state, page)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = manga_details(&doc, &base)?;
        let chapters = chapters(&doc, &base)?;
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let encoded = decode_params(&response.text())?;
        let data = decrypt_chapter_data(&encoded)?;
        Ok(data
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| missing("missing image url"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_urls_skip_empty_filters() {
        let state = SearchState {
            area: "riben".to_owned(),
            state: String::new(),
            order: "views".to_owned(),
        };
        assert_eq!(
            category_url(&state, 1),
            "https://manwame.com/category/area/riben/order/views/page/1?format=json"
        );
        assert_eq!(
            category_url(&SearchState::default(), 2),
            "https://manwame.com/category/order/views/page/2?format=json"
        );
    }

    #[test]
    fn search_urls_escape_spaces() {
        assert_eq!(
            search_url(" to love ", 1),
            "https://manwame.com/search?q=to%20love&format=json&page=1"
        );
    }

    #[test]
    fn update_dates_use_the_shanghai_offset() {
        assert_eq!(
            parse_update_date(Some("2024-01-01 00:00")),
            1_704_038_400_000
        );
        assert_eq!(parse_update_date(None), 0);
        assert_eq!(parse_update_date(Some("좋아")), 0);
    }
}
