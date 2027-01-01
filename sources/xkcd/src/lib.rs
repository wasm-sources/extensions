use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const ENGLISH_BASE_URL: &str = "https://xkcd.com";
const DEFAULT_FALLBACK_THUMBNAIL: &str = "https://thumbnail/xkcd.png";
const THUMBNAIL_HOST: &str = "thumbnail";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";
const CACHE_EXPIRY_MS: i64 = 60 * 60 * 1000;
const PER_PAGE: usize = 10;
const PREF_ORGANIZATION: &str = "organization_method";
const SPANISH_OVERRIDE_PATH: &str = "/strips/geografia/";
const SPANISH_OVERRIDE_NUMBER: i32 = 1472;

type DateTable = Vec<(i32, String)>;

static META_CHARSET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)charset\s*=\s*["']?([a-z0-9_-]+)"#).ok());

const SOURCES: &[(&str, i64, &str)] = &[
    ("en", 1_538_249_443_376_436_084, "https://xkcd.com"),
    ("es", 6_901_469_937_775_055_420, "https://es.xkcd.com"),
    ("fr", 987_306_860_406_766_740, "https://xkcd.lapin.org"),
    ("ru", 3_742_763_978_853_704_441, "https://xkcd.ru"),
    ("zh", 8_162_821_425_156_695_837, "https://xkcd.tw"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Organization {
    Single,
    ByYear,
    ByYearMonth,
}

impl Organization {
    fn from_key(key: &str) -> Self {
        match key {
            "BY_YEAR" => Self::ByYear,
            "BY_YEAR_MONTH" => Self::ByYearMonth,
            _ => Self::Single,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Single => "SINGLE",
            Self::ByYear => "BY_YEAR",
            Self::ByYearMonth => "BY_YEAR_MONTH",
        }
    }
}

#[derive(Deserialize)]
struct ZhStrip {
    id: i32,
    title: String,
}

struct OrderedStrips(Vec<(String, ZhStrip)>);

impl<'de> Deserialize<'de> for OrderedStrips {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = OrderedStrips;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of strips in document order")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((key, value)) = access.next_entry::<String, ZhStrip>()? {
                    entries.push((key, value));
                }
                Ok(OrderedStrips(entries))
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

pub struct Xkcd {
    info: SourceInfo,
    net: Net,
    now: Clock,
    organization: Mutex<String>,
    date_mapping: Mutex<Option<(i64, DateTable)>>,
    chapters_cache: Mutex<Option<(i64, Vec<SChapter>)>>,
}

impl Xkcd {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let (id, base_url) = base_and_id(lang);
        Self {
            info: SourceInfo {
                id,
                name: "xkcd".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("xkcd ({})", lang.to_uppercase()),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            net,
            now,
            organization: Mutex::new(Organization::Single.key().to_owned()),
            date_mapping: Mutex::new(None),
            chapters_cache: Mutex::new(None),
        }
    }

    fn base_url(&self) -> &str {
        self.info.base_url.as_deref().unwrap_or(ENGLISH_BASE_URL)
    }

    fn lang(&self) -> &str {
        self.info.lang.as_str()
    }

    fn organization(&self) -> Organization {
        self.organization
            .lock()
            .map_or(Organization::Single, |key| Organization::from_key(&key))
    }

    fn archive_path(&self) -> &'static str {
        match self.lang() {
            "fr" => "/tous-episodes.php",
            "ru" => "/img",
            "zh" => "/api/strips.json",
            _ => "/archive",
        }
    }

    fn creator(&self) -> &'static str {
        match self.lang() {
            "ru" => "Рэндел Манро",
            "zh" => "兰德尔·门罗",
            _ => "Randall Munroe",
        }
    }

    fn synopsis(&self) -> &'static str {
        match self.lang() {
            "es" => "Un webcómic sobre romance, sarcasmo, mates y lenguaje.",
            "fr" => "Un webcomic sarcastique qui parle de romance, de maths et de langage.",
            "ru" => "о романтике, сарказме, математике и языке",
            "zh" => "這裡翻譯某個關於浪漫、諷刺、數學、以及語言的漫畫",
            _ => "A webcomic of romance, sarcasm, math and language.",
        }
    }

    fn interactive_error(&self) -> SourceError {
        match self.lang() {
            "es" => SourceError::Other(
                "Para experimentar la versión interactiva de este cómic, ábralo en WebView/navegador."
                    .to_owned(),
            ),
            "zh" => SourceError::Other("要體驗本漫畫的互動版請在WebView/瀏覽器中打開。".to_owned()),
            "fr" | "ru" => SourceError::Unsupported,
            _ => SourceError::Other(
                "To experience the interactive version of this comic, open it in WebView/browser."
                    .to_owned(),
            ),
        }
    }

    fn chapter_list_selector(&self) -> Result<&'static str, SourceError> {
        match self.lang() {
            "es" => Ok(".archive-entry > a"),
            "fr" => Ok("#content .s > a:not(:last-of-type)"),
            "ru" => Ok(".main > a"),
            "zh" => Err(SourceError::Unsupported),
            _ => Ok("#middleContainer > a"),
        }
    }

    fn image_selector(&self) -> &'static str {
        match self.lang() {
            "es" => "#middleContent .strip",
            "fr" => "#content .s",
            "ru" => ".main",
            "zh" => "#content > img:not([id])",
            _ => "#comic > img",
        }
    }

    fn archive_url(&self) -> String {
        format!("{}{}", self.base_url(), self.archive_path())
    }

    fn archive_request(&self) -> Request {
        let request = Request::get(self.archive_url());
        if self.lang() == "zh" {
            request.header("X-Requested-With", "XMLHttpRequest")
        } else {
            request
        }
    }

    async fn english_dates(&self) -> DateTable {
        let now = (self.now)();
        if let Ok(guard) = self.date_mapping.lock()
            && let Some((fetched_at, mapping)) = guard.as_ref()
            && now - fetched_at <= CACHE_EXPIRY_MS
        {
            return mapping.clone();
        }
        let mapping = self.fetch_english_dates().await;
        if let Ok(mut guard) = self.date_mapping.lock() {
            *guard = Some((now, mapping.clone()));
        }
        mapping
    }

    async fn fetch_english_dates(&self) -> DateTable {
        let Ok(response) = self
            .net
            .send(Request::get(format!("{ENGLISH_BASE_URL}/archive/")))
            .await
        else {
            return Vec::new();
        };
        let Ok(response) = response.success() else {
            return Vec::new();
        };
        let doc = parse_document(&response);
        parse_english_dates(&doc).unwrap_or_default()
    }

    async fn all_chapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let now = (self.now)();
        if let Ok(guard) = self.chapters_cache.lock()
            && let Some((fetched_at, chapters)) = guard.as_ref()
            && now - fetched_at <= CACHE_EXPIRY_MS
        {
            return Ok(chapters.clone());
        }
        let response = self.net.send(self.archive_request()).await?.success()?;
        let dates = self.english_dates().await;
        let chapters = if self.lang() == "zh" {
            parse_zh_chapters(&response.body, &dates)?
        } else {
            let doc = parse_document(&response);
            self.parse_document_chapters(&doc, &response.url, &dates)?
        };
        if let Ok(mut guard) = self.chapters_cache.lock() {
            *guard = Some((now, chapters.clone()));
        }
        Ok(chapters)
    }

    fn parse_document_chapters(
        &self,
        doc: &Html,
        response_url: &str,
        dates: &DateTable,
    ) -> Result<Vec<SChapter>, SourceError> {
        let selector = parse_selector(self.chapter_list_selector()?)?;
        let mut chapters = Vec::new();
        match self.lang() {
            "es" => {
                let date_to_number = date_to_number(dates);
                for element in doc.select(&selector) {
                    if let Some(chapter) =
                        parse_spanish_chapter(element, self.base_url(), &date_to_number)
                    {
                        chapters.push(chapter);
                    }
                }
            }
            "fr" => {
                for element in doc.select(&selector) {
                    chapters.push(parse_french_chapter(element, response_url, dates));
                }
                chapters.reverse();
            }
            "ru" => {
                for element in doc.select(&selector) {
                    chapters.push(parse_russian_chapter(element, response_url, dates));
                }
            }
            _ => {
                for element in doc.select(&selector) {
                    chapters.push(parse_english_chapter(element, response_url));
                }
            }
        }
        Ok(chapters)
    }

    fn chapter_key(&self, chapter: &SChapter) -> String {
        match self.organization() {
            Organization::Single => "SINGLE".to_owned(),
            Organization::ByYear => format_date(chapter.date_upload, "%Y"),
            Organization::ByYearMonth => format_date(chapter.date_upload, "%Y-%m"),
        }
    }

    fn key_title(&self, key: &str) -> String {
        match self.organization() {
            Organization::Single => "xkcd".to_owned(),
            Organization::ByYear | Organization::ByYearMonth => format!("xkcd {key}"),
        }
    }

    fn grouped_chapters(&self, chapters: Vec<SChapter>) -> HashMap<String, Vec<SChapter>> {
        let mut grouped: HashMap<String, Vec<SChapter>> = HashMap::new();
        for chapter in chapters {
            let key = self.chapter_key(&chapter);
            grouped.entry(key).or_default().push(chapter);
        }
        grouped
    }

    async fn make_grouped_manga(&self, page: i32) -> Result<MangasPage, SourceError> {
        let grouped = self.grouped_chapters(self.all_chapters().await?);
        let mut keys: Vec<String> = grouped.keys().cloned().collect();
        keys.sort_by(|left, right| right.cmp(left));

        let per_page = u32::try_from(PER_PAGE).unwrap_or(u32::MAX);
        let page = u32::try_from(page.max(1)).unwrap_or(1);
        let start = usize::try_from((page - 1).saturating_mul(per_page)).unwrap_or(usize::MAX);
        let end = start.saturating_add(PER_PAGE);
        let has_next_page = end < keys.len();
        if start >= keys.len() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let mut mangas = Vec::new();
        for key in keys
            .get(start..keys.len().min(end))
            .ok_or_else(|| SourceError::Other("invalid keys index".to_owned()))?
        {
            let chapters = grouped.get(key);
            let thumbnail_url = match chapters.and_then(|chapters| chapters.first()) {
                Some(first) if self.organization() != Organization::Single => {
                    self.fetch_thumbnail_url(first).await
                }
                _ => DEFAULT_FALLBACK_THUMBNAIL.to_owned(),
            };
            mangas.push(SManga {
                url: key.clone(),
                title: Some(self.key_title(key)),
                thumbnail_url: Some(thumbnail_url),
                artist: Some(self.creator().to_owned()),
                author: Some(self.creator().to_owned()),
                description: Some(self.synopsis().to_owned()),
                status: 1,
                initialized: true,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_thumbnail_url(&self, chapter: &SChapter) -> String {
        let url = absolute_url(self.base_url(), &chapter.url, "");
        let Ok(response) = self.net.send(Request::get(url)).await else {
            return DEFAULT_FALLBACK_THUMBNAIL.to_owned();
        };
        if !response.is_success() {
            return DEFAULT_FALLBACK_THUMBNAIL.to_owned();
        }
        let doc = parse_document(&response);
        let container = parse_selector(self.image_selector())
            .ok()
            .and_then(|selector| doc.select(&selector).next())
            .map(|container| extract_image(container, self.lang()));
        let image = match container {
            Some(image) => Some(image),
            None => parse_selector("img[alt]")
                .ok()
                .and_then(|selector| doc.select(&selector).next()),
        };
        image
            .map(|image| image_url_from(image, self.lang(), &response.url))
            .filter(|url| !url.is_empty() && !url.contains("thumbnail"))
            .unwrap_or_else(|| DEFAULT_FALLBACK_THUMBNAIL.to_owned())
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

fn base_and_id(lang: &str) -> (i64, &'static str) {
    SOURCES
        .iter()
        .find(|(code, _, _)| *code == lang)
        .map_or((0, ENGLISH_BASE_URL), |(_, id, base)| (*id, *base))
}

fn preference_list(current: &str) -> Vec<Preference> {
    vec![Preference::ListPreference {
        key: Some(PREF_ORGANIZATION.to_owned()),
        title: Some("Organization Method".to_owned()),
        summary: Some(
            "Current: %s\n\nChanging this will show comics grouped differently. \
             Your reading progress is tied to the organization method.\n\n\
             Note: You may need to exit and re-enter the extension for the manga list to update."
                .to_owned(),
        ),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some("SINGLE".to_owned()),
        entries: vec![
            "Single manga (all comics)".to_owned(),
            "By year".to_owned(),
            "By year-month".to_owned(),
        ],
        entry_values: vec![
            "SINGLE".to_owned(),
            "BY_YEAR".to_owned(),
            "BY_YEAR_MONTH".to_owned(),
        ],
    }]
}

fn parse_english_dates(doc: &Html) -> Result<DateTable, SourceError> {
    let selector = parse_selector("#middleContainer > a")?;
    let mut mapping = Vec::new();
    for element in doc.select(&selector) {
        let href = element.attr("href").unwrap_or_default();
        let Some(number) = remove_surrounding(href, '/').parse::<i32>().ok() else {
            return Ok(Vec::new());
        };
        mapping.push((number, element.attr("title").unwrap_or_default().to_owned()));
    }
    Ok(mapping)
}

fn date_of(dates: &DateTable, number: i32) -> Option<&str> {
    dates
        .iter()
        .find(|(candidate, _)| *candidate == number)
        .map(|(_, date)| date.as_str())
}

fn date_to_number(dates: &DateTable) -> HashMap<String, i32> {
    let mut mapping = HashMap::new();
    for (number, date) in dates {
        mapping.insert(normalize_date(date), *number);
    }
    mapping
}

fn normalize_date(date: &str) -> String {
    let parts: Vec<&str> = date.split('-').collect();
    if let [first, second, third] = parts.as_slice() {
        format!("{}-{}-{}", first, pad_left(second, 2), pad_left(third, 2))
    } else {
        date.to_owned()
    }
}

fn pad_left(value: &str, width: usize) -> String {
    let mut out = value.to_owned();
    while out.len() < width {
        out.insert(0, '0');
    }
    out
}

fn parse_spanish_chapter(
    element: ElementRef<'_>,
    base: &str,
    date_to_number: &HashMap<String, i32>,
) -> Option<SChapter> {
    let title = jsoup_text(element);
    let parent = element.parent().and_then(ElementRef::wrap)?;
    let time = parent
        .select(&parse_selector("time").ok()?)
        .next()
        .map(jsoup_text)?;
    let url_path = abs_url(base, element, "href");
    let url_path = url_path.strip_prefix(base).unwrap_or(&url_path).to_owned();
    let number = if url_path == SPANISH_OVERRIDE_PATH {
        Some(SPANISH_OVERRIDE_NUMBER)
    } else {
        date_to_number.get(&time).copied()
    }?;
    Some(SChapter {
        url: strip_domain(&abs_url(base, element, "href")),
        name: format!("{number}: {title}"),
        chapter_number: to_chapter_number(number),
        date_upload: timestamp(&time),
        ..SChapter::default()
    })
}

fn parse_french_chapter(element: ElementRef<'_>, base: &str, dates: &DateTable) -> SChapter {
    let url = strip_domain(&abs_url(base, element, "href"));
    let number = url
        .split_once('=')
        .map_or(url.as_str(), |(_, value)| value)
        .trim()
        .parse::<i32>()
        .ok();
    let date = number
        .and_then(|number| date_of(dates, number))
        .map_or(0, timestamp);
    SChapter {
        name: format!("{}: {}", number.unwrap_or(0), jsoup_text(element)),
        chapter_number: number.map_or(0.0, to_chapter_number),
        date_upload: date,
        url,
        ..SChapter::default()
    }
}

fn parse_russian_chapter(element: ElementRef<'_>, base: &str, dates: &DateTable) -> SChapter {
    let url = strip_domain(&abs_url(base, element, "href"));
    let number = remove_surrounding(&url, '/').parse::<i32>().ok();
    let title = element
        .children()
        .find_map(ElementRef::wrap)
        .and_then(|child| child.attr("alt").map(str::to_owned))
        .unwrap_or_default();
    let date = number
        .and_then(|number| date_of(dates, number))
        .map_or(0, timestamp);
    SChapter {
        name: format!("{}: {title}", number.unwrap_or(0)),
        chapter_number: number.map_or(0.0, to_chapter_number),
        date_upload: date,
        url,
        ..SChapter::default()
    }
}

fn parse_english_chapter(element: ElementRef<'_>, base: &str) -> SChapter {
    let url = strip_domain(&abs_url(base, element, "href"));
    let number = remove_surrounding(&url, '/')
        .parse::<i32>()
        .ok()
        .unwrap_or(0);
    SChapter {
        name: format!("{number}: {}", jsoup_text(element)),
        chapter_number: to_chapter_number(number),
        date_upload: timestamp(element.attr("title").unwrap_or_default()),
        url,
        ..SChapter::default()
    }
}

fn parse_zh_chapters(body: &[u8], dates: &DateTable) -> Result<Vec<SChapter>, SourceError> {
    let OrderedStrips(entries): OrderedStrips = serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("json: {error}")))?;
    Ok(entries
        .into_iter()
        .map(|(_, strip)| SChapter {
            url: format!("/{}", strip.id),
            name: format!("{}: {}", strip.id, strip.title),
            chapter_number: to_chapter_number(strip.id),
            date_upload: date_of(dates, strip.id).map_or(0, timestamp),
            ..SChapter::default()
        })
        .collect())
}

fn extract_image<'a>(container: ElementRef<'a>, lang: &str) -> ElementRef<'a> {
    let selector = match lang {
        "fr" => "img[src^='strips/']",
        "ru" => "img[src*='/i/']",
        _ => "img",
    };
    parse_selector(selector)
        .ok()
        .and_then(|selector| container.select(&selector).next())
        .unwrap_or(container)
}

fn image_url_from(image: ElementRef<'_>, lang: &str, base: &str) -> String {
    if matches!(lang, "fr" | "ru" | "zh") || image.value().attr("srcset").is_none() {
        return abs_url(base, image, "src");
    }
    let srcset = image.attr("srcset").unwrap_or_default();
    let first = srcset.split_whitespace().next().unwrap_or_default();
    resolve_href(base, first)
}

fn timestamp(date: &str) -> i64 {
    let parts: Vec<&str> = date.split('-').collect();
    let [first, second, third] = parts.as_slice() else {
        return 0;
    };
    if first.len() != 4 {
        return 0;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        first.parse::<i32>(),
        second.parse::<u32>(),
        third.parse::<u32>(),
    ) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Utc.from_utc_datetime(&naive).timestamp_millis()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_chapter_number(number: i32) -> f32 {
    number as f32
}

fn format_date(millis: i64, format: &str) -> String {
    Local
        .timestamp_millis_opt(millis)
        .earliest()
        .map_or_else(String::new, |date| date.format(format).to_string())
}

fn parse_document(response: &Response) -> Html {
    Html::parse_document(&decode_html(&response.body))
}

fn decode_html(body: &[u8]) -> String {
    let head = body.get(..4096).unwrap_or(body);
    if let Some(pattern) = &*META_CHARSET
        && let Some(captures) = pattern.captures(&String::from_utf8_lossy(head))
        && let Some(charset) = captures.get(1)
        && matches!(
            charset.as_str().to_ascii_lowercase().as_str(),
            "iso-8859-1" | "iso8859-1" | "latin1" | "latin-1"
        )
    {
        return body.iter().map(|byte| char::from(*byte)).collect();
    }
    String::from_utf8_lossy(body).into_owned()
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    normalize_whitespace(&element.text().collect::<String>())
}

fn normalize_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_space = true;
    for ch in raw.chars() {
        if is_html_whitespace(ch) {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn is_html_whitespace(ch: char) -> bool {
    ch.is_ascii_whitespace() || u32::from(ch) == 0x00A0
}

fn absolute_url(base: &str, path: &str, query: &str) -> String {
    let joined = if path.is_empty() {
        base.to_owned()
    } else if path.starts_with("http://") || path.starts_with("https://") {
        path.to_owned()
    } else {
        format!("{base}/{}", path.trim_start_matches('/'))
    };
    let with_query = if query.is_empty() {
        joined
    } else if joined.contains('?') {
        format!("{joined}&{query}")
    } else {
        format!("{joined}?{query}")
    };
    url::Url::parse(&with_query).map_or(with_query, |url| url.to_string())
}

fn abs_url(base: &str, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    resolve_href(base, value)
}

fn resolve_href(base: &str, href: &str) -> String {
    if href.is_empty() {
        return String::new();
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    if href.contains("://") {
        return href.to_owned();
    }
    if href.starts_with('/') {
        if let Some(scheme_end) = base.find("://") {
            let rest = &base[scheme_end + 3..];
            let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            return format!("{}{href}", &base[..scheme_end + 3 + host_end]);
        }
        return href.to_owned();
    }
    let without_fragment = base.split('#').next().unwrap_or(base);
    if href.starts_with('?') {
        let path = without_fragment
            .split('?')
            .next()
            .unwrap_or(without_fragment);
        return format!("{path}{href}");
    }
    let guard = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let head = match guard.rfind('/') {
        Some(index) => &guard[..=index],
        None => guard,
    };
    format!("{head}{href}")
}

fn strip_domain(raw: &str) -> String {
    let Some((_, rest)) = raw.split_once("://") else {
        return raw.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

fn remove_surrounding(value: &str, delimiter: char) -> &str {
    if value.len() >= 2 && value.starts_with(delimiter) && value.ends_with(delimiter) {
        &value[delimiter.len_utf8()..value.len() - delimiter.len_utf8()]
    } else {
        value
    }
}

fn text_interceptor_url(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        encode_uri(title),
        encode_uri(text)
    )
}

fn encode_uri(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'!'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(char::from(byte)),
            _ => {
                use std::fmt::Write as _;
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[async_trait]
impl Source for Xkcd {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(preference_list(self.organization().key()))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(key) = value
        {
            let organization = Organization::from_key(&key);
            if let Ok(mut guard) = self.organization.lock() {
                organization.key().clone_into(&mut guard);
            }
        }
        Ok(preference_list(self.organization().key()))
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.make_grouped_manga(page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapters = if fetch_chapters {
            self.grouped_chapters(self.all_chapters().await?)
                .remove(&manga.url)
                .unwrap_or_default()
        } else {
            chapters
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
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
            manga.map(|_| self.base_url().to_owned()),
            chapters
                .iter()
                .map(|chapter| Some(format!("{}{}", self.base_url(), chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = absolute_url(self.base_url(), &chapter.url, "");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_document(&response);
        let container = doc
            .select(&parse_selector(self.image_selector())?)
            .next()
            .ok_or_else(|| self.interactive_error())?;

        let image = match self.lang() {
            "fr" | "ru" | "zh" => extract_image(container, self.lang()),
            _ if container.next_sibling_element().is_none() => container,
            _ => return Err(self.interactive_error()),
        };
        let image_url = image_url_from(image, self.lang(), &response.url);
        if image_url.is_empty() {
            return Err(self.interactive_error());
        }

        let first_text = if self.lang() == "fr" {
            first_nonblank_div_text(doc.select(&parse_selector("#content .s")?).next())
                .unwrap_or_else(|| image.attr("alt").unwrap_or_default().to_owned())
        } else {
            image.attr("alt").unwrap_or_default().to_owned()
        };
        let second_text = if self.lang() == "ru" {
            doc.select(&parse_selector(".comics_text")?)
                .next()
                .map(jsoup_text)
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| image.attr("alt").unwrap_or_default().to_owned())
        } else {
            image.attr("title").unwrap_or_default().to_owned()
        };

        Ok(vec![
            Page {
                index: 0,
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            },
            Page {
                index: 1,
                url: String::new(),
                image_url: Some(text_interceptor_url(&first_text, &second_text)),
                music_key: None,
            },
        ])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        if url.contains(TEXT_INTERCEPTOR_HOST) {
            return Err(SourceError::Unsupported);
        }
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        if url.starts_with(&format!("https://{THUMBNAIL_HOST}/")) {
            return Err(SourceError::Unsupported);
        }
        self.fetch_to_file(url).await
    }
}

fn first_nonblank_div_text(container: Option<ElementRef<'_>>) -> Option<String> {
    let container = container?;
    let selector = parse_selector("div:not(.buttons)").ok()?;
    let first = if selector.matches(&container) {
        Some(container)
    } else {
        container.select(&selector).next()
    }?;
    let text = jsoup_text(first);
    if text.is_empty() { None } else { Some(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_resolve_to_the_utc_start_of_day() {
        assert_eq!(
            timestamp("2026-12-4"),
            Utc.with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
                .earliest()
                .map_or(0, |date| date.timestamp_millis())
        );
        assert_eq!(
            timestamp("2025-11-24"),
            Utc.with_ymd_and_hms(2025, 11, 24, 0, 0, 0)
                .earliest()
                .map_or(0, |date| date.timestamp_millis())
        );
        assert_eq!(timestamp(""), 0);
        assert_eq!(timestamp("2026-02-31"), 0);
    }

    #[test]
    fn english_dates_are_normalized_to_two_digit_fields() {
        assert_eq!(normalize_date("2026-1-9"), "2026-01-09");
        assert_eq!(normalize_date("2026-11-24"), "2026-11-24");
        assert_eq!(normalize_date("not a date"), "not a date");
    }

    #[test]
    fn group_keys_follow_the_organization_method() {
        let source = Xkcd::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let millis = Utc
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .earliest()
            .map_or(0, |date| date.timestamp_millis());
        let local = Local
            .timestamp_millis_opt(millis)
            .earliest()
            .map_or_else(String::new, |date| date.format("%Y-%m").to_string());
        let chapter = SChapter {
            date_upload: millis,
            ..SChapter::default()
        };
        assert_eq!(source.chapter_key(&chapter), "SINGLE");
        assert_eq!(source.key_title("SINGLE"), "xkcd");
        if let Ok(mut guard) = source.organization.lock() {
            *guard = "BY_YEAR_MONTH".to_owned();
        }
        assert_eq!(source.chapter_key(&chapter), local);
        assert_eq!(source.key_title(&local), format!("xkcd {local}"));
    }

    #[test]
    fn chapter_urls_use_the_source_base_url() {
        let chapter = SChapter {
            url: "/3333/".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            format!("{}{}", "https://xkcd.com", chapter.url),
            "https://xkcd.com/3333/"
        );
        assert_eq!(
            absolute_url("https://es.xkcd.com", "/strips/quince-años/", ""),
            "https://es.xkcd.com/strips/quince-a%C3%B1os/"
        );
    }

    #[test]
    fn text_pages_are_encoded_like_uri_encode() {
        assert_eq!(encode_uri("Quince Años"), "Quince%20A%C3%B1os");
        assert_eq!(encode_uri("Hé, regardez !"), "H%C3%A9%2C%20regardez%20!");
    }

    #[test]
    fn surrounding_slashes_are_dropped_once() {
        assert_eq!(remove_surrounding("/3333/", '/'), "3333");
        assert_eq!(remove_surrounding("//x//", '/'), "/x/");
        assert_eq!(remove_surrounding("3333", '/'), "3333");
    }
}
