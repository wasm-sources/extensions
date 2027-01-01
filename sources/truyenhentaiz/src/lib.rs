#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveDateTime};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://truyenhentaiz.net";
const SOURCE_ID: i64 = 7_162_158_808_407_514_407;
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const GENRE_TITLE: &str = "Thể loại";
const ALL_GENRES: &str = "Tất cả";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const POPULAR_PATH: &str = "/xem-nhieu-nhat";
const LATEST_PATH: &str = "/moi-cap-nhat";
const BANNER_FILE: &str = "bn.png";

const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;

const SECOND_MS: i64 = 1_000;
const MINUTE_MS: i64 = 60 * SECOND_MS;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
const VIETNAM_OFFSET_MS: i64 = 7 * HOUR_MS;

static MULTIPLE_SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());
static RELATIVE_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

struct Genre {
    name: String,
    slug: String,
}

pub struct TruyenHentaiz {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    genres: Mutex<Option<Vec<Genre>>>,
}

impl TruyenHentaiz {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TruyenHentaiz".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("TruyenHentaiz ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    fn preferences_for(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_MESSAGE.to_owned()),
            text: None,
        }]
    }

    fn apply_preference(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text)) = (position, value) else {
            return;
        };
        let next = if text.trim().is_empty() {
            Some(DEFAULT_BASE_URL.to_owned())
        } else {
            http_url(&text).map(|url| origin(&url))
        };
        if let Some(url) = next
            && let Ok(mut guard) = self.base_url.lock()
        {
            *guard = url;
        }
    }

    fn cached_genres(&self) -> Option<Vec<Genre>> {
        self.genres
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|genres| clone_genres(genres)))
    }

    async fn load_genres(&self) -> Result<Vec<Genre>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let (document, base) = self.get_document(&format!("{}/", self.base_url())).await?;
        let genres = parse_genres(&document, &base)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(clone_genres(&genres));
        }
        Ok(genres)
    }

    fn genre_slug(&self, filters: &[FilterChange]) -> Option<String> {
        let change = filters.iter().find(|change| change.position == 0)?;
        let state = usize::try_from(change.select_state?).ok()?;
        if state == 0 {
            return None;
        }
        let genres = self.cached_genres()?;
        genres.get(state - 1).map(|genre| genre.slug.clone())
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    fn request_url(&self, path: &str) -> Result<String, SourceError> {
        Url::parse(&format!("{}{path}", self.base_url()))
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn list_page(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = paged_url(&self.base_url(), path, page);
        let (document, base) = self.get_document(&url).await?;
        parse_manga_page(&document, &base, &url)
    }

    async fn manga_at(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|segments| segments.filter(|part| !part.is_empty()).collect());
        let detail_path = match segments.as_slice() {
            [only] if only.to_ascii_lowercase().ends_with(".html") => url.path().to_owned(),
            [first, second]
                if second.starts_with("chapter-")
                    && second.to_ascii_lowercase().ends_with(".html") =>
            {
                format!("/{first}.html")
            }
            _ => return Ok(None),
        };
        let manga = SManga {
            url: detail_path,
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn clone_genres(genres: &[Genre]) -> Vec<Genre> {
    genres
        .iter()
        .map(|genre| Genre {
            name: genre.name.clone(),
            slug: genre.slug.clone(),
        })
        .collect()
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn origin(url: &Url) -> String {
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

#[must_use]
pub fn paged_url(base_url: &str, path: &str, page: i32) -> String {
    if page > 1 {
        format!("{base_url}{path}/page/{page}")
    } else {
        format!("{base_url}{path}")
    }
}

#[must_use]
pub fn search_url(base_url: &str, page: i32, query: &str) -> String {
    let encoded = encode_query(query);
    if page > 1 {
        format!("{base_url}/page/{page}?s={encoded}")
    } else {
        format!("{base_url}/?s={encoded}")
    }
}

#[must_use]
pub fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[must_use]
pub fn current_page(request_url: &str) -> i32 {
    let Ok(url) = Url::parse(request_url) else {
        return 1;
    };
    let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
    segments
        .iter()
        .position(|segment| *segment == "page")
        .and_then(|index| segments.get(index + 1))
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
}

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .attr(attr)
        .map_or_else(String::new, |value| resolve_url(base, value))
}

fn extract_image_url(base: &Url, element: ElementRef<'_>) -> Option<String> {
    ["src", "data-src"].iter().find_map(|attr| {
        let url = abs_url(base, element, attr);
        (!url.is_empty()).then_some(url)
    })
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href")
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = element
        .select(&sel("div.card-manga-body > a[href]")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let title = link
        .select(&sel("h2.card-manga-title")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = element
        .select(&sel("img.card-img-top")?)
        .next()
        .and_then(|image| extract_image_url(base, image));
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn parse_manga_page(
    document: &Html,
    base: &Url,
    request_url: &str,
) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for card in document.select(&sel("section.container-box-manga .card.card-manga")?) {
        mangas.push(manga_from_element(card, base)?);
    }
    let next = current_page(request_url) + 1;
    let next_link = sel(&format!(".pagination a.page-link[data-page=\"{next}\"]"))?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next_link).next().is_some(),
    })
}

fn status_text(info: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let spans = sel("span")?;
    let strongs = sel("strong")?;
    for span in info.select(&spans) {
        if jsoup_text(span).to_lowercase().contains("status:")
            && let Some(strong) = span.select(&strongs).next()
        {
            return Ok(Some(jsoup_text(strong)));
        }
    }
    Ok(None)
}

#[must_use]
pub fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return UNKNOWN;
    };
    let status = status.to_lowercase();
    if status.contains("đang tiến hành")
        || status.contains("đang cập nhật")
        || status.contains("ongoing")
    {
        ONGOING
    } else if status.contains("hoàn thành")
        || status.contains("full")
        || status.contains("completed")
    {
        COMPLETED
    } else if status.contains("tạm ngưng") || status.contains("tạm dừng") {
        ON_HIATUS
    } else {
        UNKNOWN
    }
}

fn parsed_rating(document: &Html) -> Option<ext_common::api::MangaRating> {
    static RATING: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"([0-9]+(?:[.,][0-9]+)?)\s*/\s*5\s*-\s*\(\s*([0-9.,]+)\s*bình chọn\)")
            .ok()
    });
    let html = document.html();
    let captures = RATING.as_ref()?.captures(&html)?;
    let score = captures
        .get(1)?
        .as_str()
        .replace(',', ".")
        .parse::<f64>()
        .ok()?;
    let votes = i32::try_from(parse_count(captures.get(2)?.as_str())?).ok()?;
    if score > 0.0 && votes > 0 {
        ext_common::metadata::rating_from_scale(score, 5.0, Some(votes))
    } else {
        None
    }
}
fn parse_details(document: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title = document
        .select(&sel(".card.mb-3 h3.card-title, .pagetitle h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = document
        .select(&sel(".card.mb-3 img.single-thumbnail, .card.mb-3 img")?)
        .next()
        .and_then(|image| extract_image_url(base, image));
    let info = document.select(&sel(".card.mb-3 .manga-info")?).next();
    let country = document
        .select(&sel("a[href*='/country/']")?)
        .next()
        .map(jsoup_text);
    let mut seen = std::collections::HashSet::new();
    let status = info.and_then(|info| status_text(info).ok().flatten());
    let genre = info.and_then(|info| {
        let links = sel(".categories a").ok()?;
        let names: Vec<String> = info.select(&links).map(jsoup_text).collect();
        (!names.is_empty()).then(|| names.join(", "))
    });
    let description = document
        .select(&sel(".card.mb-3 p.desc")?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        description,
        genres: genre
            .iter()
            .flat_map(|s| s.split(", "))
            .filter(|s| !s.is_empty() && seen.insert(*s))
            .map(str::to_owned)
            .collect(),
        content_rating: Some(ext_common::api::ContentRating::Adults),
        original_language: match country.as_deref() {
            Some("Nhật Bản") => Some("ja"),
            Some("Hàn Quốc") => Some("ko"),
            Some("Trung Quốc") => Some("zh"),
            _ => None,
        }
        .map(str::to_owned),
        extra_info: [("Quốc gia", country)]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value,
                    })
            })
            .collect(),
        stats: ext_common::api::MangaStats {
            views: info
                .and_then(|e| e.select(&sel("span:has(i.bi-eye) strong").ok()?).next())
                .and_then(|e| parse_count(&jsoup_text(e))),
            ..Default::default()
        },
        rating: parsed_rating(document),
        genre: None,
        status: parse_status(status.as_deref()),
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_items(document: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    let cards = sel("div.card")?;
    let card_title = sel("h2.card-title")?;
    let list_items = sel("li.list-group-item")?;
    let anchors = sel("a[href]")?;
    let mut items = Vec::new();
    for card in document.select(&cards) {
        let is_chapters = card
            .select(&card_title)
            .any(|title| jsoup_text(title).to_lowercase().contains("chapters"));
        if !is_chapters {
            continue;
        }
        items.extend(
            card.select(&list_items)
                .filter(|item| item.select(&anchors).next().is_some()),
        );
    }
    if !items.is_empty() {
        return Ok(items);
    }
    let chapter_anchors = sel("a[href*='/chapter-']")?;
    Ok(document
        .select(&list_items)
        .filter(|item| item.select(&chapter_anchors).next().is_some())
        .collect())
}

fn parse_chapters(document: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let anchors = sel("a[href]")?;
    let bold = sel("span.fw-bold")?;
    let dates = sel("em")?;
    let mut chapters = Vec::new();
    for item in chapter_items(document)? {
        let Some(link) = item.select(&anchors).next() else {
            continue;
        };
        let name = link
            .select(&bold)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        let date = item.select(&dates).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            stats: ext_common::api::ChapterStats {
                views: item
                    .select(&sel("span.badge")?)
                    .next()
                    .and_then(|e| parse_count(&jsoup_text(e))),
                likes: None,
            },
            date_upload: parse_chapter_date(date.as_deref(), now),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[must_use]
pub fn parse_chapter_date(text: Option<&str>, now: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    if text.trim().is_empty() {
        return 0;
    }
    let normalized = MULTIPLE_SPACES.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, " ").into_owned(),
    );
    let relative = parse_relative_date(&normalized.to_lowercase(), now);
    if relative != 0 {
        return relative;
    }
    parse_absolute_date(&normalized).unwrap_or(0)
}

#[must_use]
pub fn parse_relative_date(text: &str, now: i64) -> i64 {
    if text == "mới" || text.contains("vừa xong") {
        return now;
    }
    let Some(amount) = RELATIVE_NUMBER
        .as_ref()
        .and_then(|regex| regex.find(text))
        .and_then(|found| found.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let unit = if text.contains("giây") {
        SECOND_MS
    } else if text.contains("phút") {
        MINUTE_MS
    } else if text.contains("giờ") {
        HOUR_MS
    } else if text.contains("ngày") {
        DAY_MS
    } else if text.contains("tuần") {
        7 * DAY_MS
    } else if text.contains("tháng") {
        30 * DAY_MS
    } else if text.contains("năm") {
        365 * DAY_MS
    } else {
        return 0;
    };
    now - amount * unit
}

#[must_use]
pub fn parse_absolute_date(text: &str) -> Option<i64> {
    if let Ok(datetime) = NaiveDateTime::parse_from_str(text, "%H:%M %d-%m-%Y") {
        return Some(datetime.and_utc().timestamp_millis() - VIETNAM_OFFSET_MS);
    }
    let date = NaiveDate::parse_from_str(text, "%d-%m-%Y").ok()?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    Some(midnight.and_utc().timestamp_millis() - VIETNAM_OFFSET_MS)
}

fn is_banner(image_url: &str) -> bool {
    Url::parse(image_url)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.next_back().map(str::to_owned))
        })
        .is_some_and(|last| last == BANNER_FILE)
}

fn chapter_image_urls(
    document: &Html,
    base: &Url,
    css: &str,
    only_with_source: bool,
) -> Result<Vec<String>, SourceError> {
    let mut urls: Vec<String> = Vec::new();
    for image in document.select(&sel(css)?) {
        if only_with_source && image.attr("src").is_none() && image.attr("data-src").is_none() {
            continue;
        }
        let Some(url) = extract_image_url(base, image) else {
            continue;
        };
        if url.starts_with("data:") || is_banner(&url) {
            continue;
        }
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    Ok(urls)
}

fn parse_genres(document: &Html, base: &Url) -> Result<Vec<Genre>, SourceError> {
    let items = sel("#sidebar > ul.sidebar-nav > li.nav-item")?;
    let links = sel("a[href*='/category/']")?;
    let mut genres: Vec<Genre> = Vec::new();
    for item in document.select(&items) {
        let has_genre_link = item.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "a" && jsoup_text(child).to_lowercase().contains("thể loại")
        });
        if !has_genre_link {
            continue;
        }
        for link in item.select(&links) {
            let name = jsoup_text(link);
            if name.is_empty() {
                continue;
            }
            let Ok(url) = Url::parse(&abs_url(base, link, "href")) else {
                continue;
            };
            let Some(slug) = url
                .path_segments()
                .and_then(|segments| segments.filter(|part| !part.is_empty()).nth(1))
            else {
                continue;
            };
            if genres.iter().any(|genre| genre.slug == slug) {
                continue;
            }
            genres.push(Genre {
                name,
                slug: slug.to_owned(),
            });
        }
    }
    Ok(genres)
}

fn genre_filter(genres: &[Genre]) -> Filter {
    let mut values = vec![ALL_GENRES.to_owned()];
    values.extend(genres.iter().map(|genre| genre.name.clone()));
    Filter::Select {
        name: GENRE_TITLE.to_owned(),
        values,
        default: 0,
    }
}

#[async_trait]
impl Source for TruyenHentaiz {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(if genres.is_empty() {
                Vec::new()
            } else {
                vec![genre_filter(&genres)]
            });
        }
        let _preload = self.load_genres().await;
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_for())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.apply_preference(position, value);
        Ok(self.preferences_for())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_page(POPULAR_PATH, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_page(LATEST_PATH, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_at(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if query.trim().is_empty() {
            return match self.genre_slug(filters) {
                Some(slug) => self.list_page(&format!("/category/{slug}"), page).await,
                None => self.list_page(POPULAR_PATH, page).await,
            };
        }
        let url = search_url(&self.base_url(), page, query);
        let (document, base) = self.get_document(&url).await?;
        parse_manga_page(&document, &base, &url)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let url = self.request_url(&manga.url)?;
        let (document, base) = self.get_document(&url).await?;
        let details = if fetch_details {
            parse_details(&document, &base, &manga)?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            parse_chapters(&document, &base, (self.now)())?
        } else {
            chapters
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
        let base = self.base_url();
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.request_url(&chapter.url)?;
        let (document, base) = self.get_document(&url).await?;
        let mut urls = chapter_image_urls(&document, &base, "#chapter-content img", true)?;
        if urls.is_empty() {
            urls = chapter_image_urls(
                &document,
                &base,
                "#chapter-content img, .chapter-content img",
                false,
            )?;
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://truyenhentaiz.net";

    #[test]
    fn paged_urls_only_use_pages_after_the_first() {
        assert_eq!(
            paged_url(BASE, "/xem-nhieu-nhat", 1),
            format!("{BASE}/xem-nhieu-nhat")
        );
        assert_eq!(
            paged_url(BASE, "/xem-nhieu-nhat", 3),
            format!("{BASE}/xem-nhieu-nhat/page/3")
        );
    }

    #[test]
    fn search_urls_put_the_query_on_the_root_or_the_page_path() {
        assert_eq!(search_url(BASE, 1, "love"), format!("{BASE}/?s=love"));
        assert_eq!(search_url(BASE, 2, "a b"), format!("{BASE}/page/2?s=a%20b"));
    }

    #[test]
    fn the_current_page_comes_from_the_path_segments() {
        assert_eq!(current_page("https://truyenhentaiz.net/xem-nhieu-nhat"), 1);
        assert_eq!(
            current_page("https://truyenhentaiz.net/xem-nhieu-nhat/page/4"),
            4
        );
        assert_eq!(current_page("https://truyenhentaiz.net/page/2?s=love"), 2);
        assert_eq!(current_page("not a url"), 1);
    }

    #[test]
    fn ratings_and_view_counts_use_local_separators() {
        let doc = Html::parse_document("<p>4,5 / 5 - (1.234 bình chọn)</p>");
        let rating = parsed_rating(&doc).unwrap();
        assert_eq!(rating.score, 90);
        assert_eq!(rating.votes, Some(1234));
        assert_eq!(parse_count("21.8M"), Some(21_800_000));
    }
    #[test]
    fn status_labels_map_to_manga_statuses() {
        assert_eq!(parse_status(None), UNKNOWN);
        assert_eq!(parse_status(Some("Đang tiến hành")), ONGOING);
        assert_eq!(parse_status(Some("FULL")), COMPLETED);
        assert_eq!(parse_status(Some("tạm NGƯNG")), ON_HIATUS);
    }

    #[test]
    fn relative_dates_use_the_recorded_clock() {
        let now = 1_700_000_000_000;
        assert_eq!(parse_relative_date("mới", now), now);
        assert_eq!(parse_relative_date("vừa xong", now), now);
        assert_eq!(parse_relative_date("3 giờ trước", now), now - 3 * HOUR_MS);
        assert_eq!(parse_relative_date("2 tuần trước", now), now - 14 * DAY_MS);
        assert_eq!(parse_relative_date("1 tháng trước", now), now - 30 * DAY_MS);
        assert_eq!(parse_relative_date("2 năm trước", now), now - 730 * DAY_MS);
        assert_eq!(parse_relative_date("không rõ", now), 0);
    }

    #[test]
    fn chapter_dates_collapse_spaces_and_fall_back_to_absolute_dates() {
        let now = 1_800_000_000_000;
        assert_eq!(
            parse_chapter_date(Some("  2 tháng   trước "), now),
            now - 60 * DAY_MS
        );
        assert_eq!(
            parse_chapter_date(Some("10:30 01-02-2021"), now),
            1_612_150_200_000
        );
        assert_eq!(
            parse_chapter_date(Some("01-02-2021"), now),
            1_612_112_400_000
        );
        assert_eq!(parse_chapter_date(Some(""), now), 0);
        assert_eq!(parse_chapter_date(None, now), 0);
    }

    #[test]
    fn absolute_dates_are_read_in_vietnam_time() {
        assert_eq!(
            parse_absolute_date("00:00 01-01-2020"),
            Some(1_577_811_600_000)
        );
        assert_eq!(parse_absolute_date("garbage"), None);
    }

    #[test]
    fn manga_urls_keep_the_decoded_path() {
        assert_eq!(
            strip_domain("https://truyenhentaiz.net/%e5%a4%b1%e8%ba%ab%e4%ba%8e%e5%ae%83.html"),
            "/失身于它.html"
        );
        assert_eq!(
            strip_domain("https://truyenhentaiz.net/a/b.html?c=d"),
            "/a/b.html?c=d"
        );
    }

    #[test]
    fn genres_are_read_from_the_sidebar_category_list() {
        let doc = Html::parse_document(
            r##"<aside id="sidebar"><ul class="sidebar-nav">
            <li class="nav-item"><a href="/"><span>Trang chủ</span></a></li>
            <li class="nav-item"><a href="#"><span>Thể loại</span></a>
            <ul><li><a href="https://truyenhentaiz.net/category/18"><span>18+</span></a></li>
            <li><a href="https://truyenhentaiz.net/category/3d-hentai"><span>3D Hentai</span></a></li>
            <li><a href="https://truyenhentaiz.net/category/3d-hentai"><span>duplicate</span></a></li></ul></li>
            </ul></aside>"##,
        );
        let base = Url::parse(&format!("{BASE}/")).expect("base");
        let genres = parse_genres(&doc, &base).expect("genres");
        let pairs: Vec<(&str, &str)> = genres
            .iter()
            .map(|genre| (genre.name.as_str(), genre.slug.as_str()))
            .collect();
        assert_eq!(pairs, vec![("18+", "18"), ("3D Hentai", "3d-hentai")]);
    }

    #[test]
    fn chapter_lists_prefer_the_chapters_card_and_skip_other_cards() {
        let doc = Html::parse_document(
            r#"<div class="card"><h2 class="card-title">Truyện liên quan</h2>
            <ul><li class="list-group-item"><a href="/a/one.html"><span class="fw-bold">One</span></a></li></ul></div>
            <div class="card"><h2 class="card-title">Chapters (2)</h2>
            <ul><li class="list-group-item"><a href="/a/series/one-shot.html"><span class="fw-bold">One Shot</span></a>
            <em>2 ngày trước</em></li></ul></div>"#,
        );
        let now = 1_800_000_000_000;
        let chapters =
            parse_chapters(&doc, &Url::parse(BASE).expect("base"), now).expect("chapters");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "One Shot");
        assert_eq!(chapters.first().unwrap().url, "/a/series/one-shot.html");
        assert_eq!(chapters.first().unwrap().date_upload, now - 2 * DAY_MS);
    }

    #[test]
    fn chapter_image_urls_drop_placeholders_and_banners() {
        let doc = Html::parse_document(
            r#"<div id="chapter-content">
            <img src="https://cdn.example/001.webp">
            <img src="data:image/gif;base64,AAA">
            <img data-src="https://cdn.example/bn.png">
            <img src="https://cdn.example/001.webp">
            </div>"#,
        );
        let urls = chapter_image_urls(
            &doc,
            &Url::parse(BASE).expect("base"),
            "#chapter-content img",
            true,
        )
        .expect("urls");
        assert_eq!(urls, vec!["https://cdn.example/001.webp"]);
    }
}
