#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, base_url, own_text, selector, strip_domain, text};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://luvevalandn1.co";
const SOURCE_ID: i64 = 4_980_383_988_041_274_982;
const PREF_CUSTOM_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Tên miền tự chọn";
const CUSTOM_URL_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static CHAPTER_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)/(?:chap|chuong|chapter)").ok());
static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)/(?:chap|chuong|chapter)-([0-9]+)").ok());
static THUMBNAIL_SIZE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-[0-9]+x[0-9]+(\.(?:jpe?g|png|webp))$").ok());
static AUTHOR_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)^\s*Tác giả:").ok());
static STATUS_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*Tình trạng:").ok());
static INTRO_TAB_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)GIỚI THIỆU").ok());
static TAG_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)^\s*Tag:").ok());

pub struct LuvEvaLand {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

impl LuvEvaLand {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LuvEvaLand".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("LuvEvaLand ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            base_url: Mutex::new(BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |url| url.clone())
    }

    async fn send(&self, url: String) -> Result<Response, SourceError> {
        let first = self.net.send(Request::get(url.clone())).await?;
        if first.code == 403 && first.header("set-cookie").is_some() && unlock_script(&first) {
            return self.net.send(Request::get(url)).await;
        }
        Ok(first)
    }

    async fn document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?.success()?;
        let final_url = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        if first_segment(&final_url) != "un-lock" {
            let doc = Html::parse_document(&response.text());
            let base = base_url(&doc, &response.url)?;
            return Ok((doc, base));
        }
        let target = final_url
            .query_pairs()
            .find(|(key, _)| key == "link")
            .map(|(_, value)| value.into_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| SourceError::Other("Blocked by unlock page".to_owned()))?;
        let response = self.send(target).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn preferences_now(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_CUSTOM_URL.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_MESSAGE.to_owned()),
            text: None,
        }]
    }
}

fn unlock_script(response: &Response) -> bool {
    let limit = response.body.len().min(1024);
    String::from_utf8_lossy(response.body.get(..limit).unwrap_or(&response.body))
        .contains("window.location.href")
}

fn first_segment(url: &Url) -> String {
    url.path_segments()
        .and_then(|mut segments| segments.next())
        .unwrap_or_default()
        .to_owned()
}

fn sanitized_base_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Some(BASE_URL.to_owned());
    }
    let parsed = Url::parse(trimmed).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin().ascii_serialization())
}

fn is_manga_path(url: &str) -> bool {
    url.contains("/truyen-tranh/")
}

fn is_chapter_url(url: &str) -> bool {
    CHAPTER_URL_RE.as_ref().is_some_and(|re| re.is_match(url))
}

fn normalize_thumbnail(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let cleaned = THUMBNAIL_SIZE_RE
        .as_ref()
        .map_or_else(|| raw.clone(), |re| re.replace_all(&raw, "$1").into_owned());
    (!cleaned.is_empty()).then_some(cleaned)
}

fn image_url(el: Option<ElementRef<'_>>, base: &Url) -> Option<String> {
    let el = el?;
    let data_src = abs_url(base, el, "data-src");
    (!data_src.is_empty()).then_some(data_src).or_else(|| {
        let src = abs_url(base, el, "src");
        (!src.is_empty()).then_some(src)
    })
}

fn manga_from(
    card: ElementRef<'_>,
    link: ElementRef<'_>,
    base: &Url,
    title_sel: &Selector,
    image_sel: &Selector,
) -> Option<SManga> {
    let manga_url = abs_url(base, link, "href");
    if !is_manga_path(&manga_url) {
        return None;
    }
    let title = card.select(title_sel).next().map(text)?;
    Some(SManga {
        url: strip_domain(&manga_url),
        title: Some(title),
        thumbnail_url: normalize_thumbnail(image_url(card.select(image_sel).next(), base)),
        ..SManga::default()
    })
}

fn popular_manga(el: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let links = selector("a[href*=\"/truyen-tranh/\"]").ok()?;
    let link = el.select(&links).find(|link| {
        let href = abs_url(base, *link, "href");
        !href.is_empty() && !is_chapter_url(&href)
    })?;
    let title_sel = selector("a.comic-name").ok()?;
    let image_sel = selector(".comic-img img, img").ok()?;
    manga_from(el, link, base, &title_sel, &image_sel)
}

fn latest_manga(el: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let links = selector(
        ".book__lg-title a[href*=\"/truyen-tranh/\"], .book__lg-image a[href*=\"/truyen-tranh/\"]",
    )
    .ok()?;
    let link = el.select(&links).next()?;
    let title_sel = selector(".book__lg-title a").ok()?;
    let image_sel = selector(".book__lg-image img, img").ok()?;
    manga_from(el, link, base, &title_sel, &image_sel)
}

fn search_manga(el: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let links = selector("td.book__list-name a[href], td.book__list-image a[href]").ok()?;
    let link = el.select(&links).next()?;
    let title_sel = selector("td.book__list-name a").ok()?;
    let image_sel = selector("td.book__list-image img, img").ok()?;
    manga_from(el, link, base, &title_sel, &image_sel)
}

fn parse_status(value: Option<&str>) -> i32 {
    let Some(value) = value else {
        return STATUS_UNKNOWN;
    };
    let lowered = value.to_lowercase();
    if lowered.contains("đang tiến hành") {
        STATUS_ONGOING
    } else if lowered.contains("hoàn thành") || lowered.contains("truyện full") {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    }
}

fn own_match<'a>(
    root: impl Iterator<Item = ElementRef<'a>>,
    pattern: Option<&Regex>,
) -> Option<ElementRef<'a>> {
    root.into_iter()
        .find(|el| pattern.is_some_and(|re| re.is_match(&own_text(*el))))
}

fn detail_author(detail: Option<ElementRef<'_>>) -> Option<String> {
    let detail = detail?;
    let blocks = selector(".book__detail-text").ok()?;
    let anchors = selector("a").ok()?;
    if let Some(block) = own_match(detail.select(&blocks), AUTHOR_RE.as_ref())
        && let Some(link) = block.select(&anchors).next()
    {
        return Some(text(link));
    }
    let comic_author = selector(".comic-author").ok()?;
    let block = detail.select(&comic_author).next()?;
    if let Some(link) = block.select(&anchors).next() {
        return Some(text(link));
    }
    let value = text(block);
    Some(
        value
            .split_once(": ")
            .map_or_else(|| value.clone(), |(_, rest)| rest.to_owned()),
    )
}

fn detail_status(doc: &Html, detail: Option<ElementRef<'_>>) -> Option<String> {
    let blocks = selector(".book__detail-text").ok()?;
    let fallback = selector(".comic-status-detail, .comic-status").ok()?;
    if let Some(detail) = detail {
        if let Some(block) = own_match(detail.select(&blocks), STATUS_RE.as_ref()) {
            return Some(text(block));
        }
        if let Some(block) = detail.select(&fallback).next() {
            return Some(text(block));
        }
    }
    doc.select(&fallback).next().map(text)
}

fn detail_genre(doc: &Html, detail: Option<ElementRef<'_>>) -> Option<String> {
    let tags = selector("a[href*=\"/the-loai/\"]").ok()?;
    let blocks = selector(".book__detail-text").ok()?;
    let mut names: Vec<String> = Vec::new();
    if let Some(detail) = detail {
        if let Some(block) = own_match(detail.select(&blocks), TAG_RE.as_ref()) {
            names.extend(block.select(&tags).map(text));
        }
        names.extend(detail.select(&tags).map(text));
    } else {
        names.extend(doc.select(&tags).map(text));
    }
    let mut seen = HashSet::new();
    let joined = names
        .into_iter()
        .filter(|name| seen.insert(name.clone()))
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn parse_description(doc: &Html) -> Option<String> {
    let tabs = selector("a[role=tab][href^='#']").ok()?;
    let intro_id = own_match(doc.select(&tabs), INTRO_TAB_RE.as_ref())
        .and_then(|tab| tab.attr("href").map(str::to_owned));
    let intro = intro_id
        .as_deref()
        .and_then(|id| selector(id).ok().and_then(|sel| doc.select(&sel).next()));
    let intro = intro.or_else(|| {
        selector("#intro-tab-content, #comic-intro, .tab-content .tab-pane.active.in, .tab-content .tab-pane.active")
            .ok()
            .and_then(|sel| doc.select(&sel).next())
    })?;
    let value = text(intro);
    (!value.is_empty()).then_some(value)
}

fn detail_block<'a>(doc: &'a Html, label: &str) -> Option<ElementRef<'a>> {
    let span = selector("span").ok()?;
    doc.select(&selector(".book__detail-text").ok()?).find(|e| {
        e.select(&span)
            .next()
            .is_some_and(|s| text(s).trim_end_matches(':') == label)
    })
}
fn detail_value(doc: &Html, label: &str) -> Option<String> {
    text(detail_block(doc, label)?)
        .split_once(':')
        .map(|(_, s)| s.trim().to_owned())
}
fn manga_stats(doc: &Html) -> Result<ext_common::api::MangaStats, SourceError> {
    let views = doc
        .select(&selector(".comic-review-inner")?)
        .next()
        .and_then(|e| {
            text(e)
                .split_once("views")
                .and_then(|(s, _)| s.split_whitespace().next_back().and_then(parse_count))
        });
    let followers = doc
        .select(&selector(".comic-follow-icon")?)
        .find(|e| e.attr("title").is_none_or(str::is_empty))
        .and_then(|e| e.parent())
        .and_then(ElementRef::wrap)
        .and_then(|e| e.select(&selector("strong").ok()?).next())
        .and_then(|e| parse_count(&text(e)));
    Ok(ext_common::api::MangaStats {
        views,
        followers,
        likes: None,
    })
}
fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let containers = selector(".book__detail-container, .book__detail-contain, .comic-info")?;
    let detail = doc.select(&containers).next();
    let titles = selector(".book__detail-name, .comic-name-detail, .comic-name")?;
    let title_el = detail
        .and_then(|detail| detail.select(&titles).next())
        .or_else(|| doc.select(&titles).next())
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbs = selector(".book__detail-image img[alt], .comic-image img[alt], img[alt]")?;
    let thumbnail = detail
        .and_then(|detail| detail.select(&thumbs).next())
        .or_else(|| {
            selector(".book__detail-image img[alt], .comic-image img[alt]")
                .ok()
                .and_then(|sel| doc.select(&sel).next())
        });

    let genre = detail_genre(doc, detail);
    let genres: Vec<String> = genre
        .as_deref()
        .unwrap_or_default()
        .split(", ")
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let votes = doc
        .select(&selector(".star-count")?)
        .filter_map(|e| parse_count(&text(e)))
        .sum::<i64>();
    let score = doc
        .select(&selector(".comic-score")?)
        .next()
        .and_then(|e| text(e).replace(',', ".").parse::<f64>().ok())
        .filter(|n| *n > 0.0 && votes > 0);
    Ok(SManga {
        url: strip_domain(&manga.url),
        title: Some(text(title_el)),
        thumbnail_url: normalize_thumbnail(image_url(thumbnail, base)),
        author: detail_author(detail),
        artist: None,
        original_language: genres
            .iter()
            .find_map(|g| ext_common::metadata::comic_type_language(g))
            .map(str::to_owned),
        content_rating: genres
            .iter()
            .any(|g| {
                matches!(
                    g.as_str(),
                    "18+" | "19+" | "Adult" | "Smut" | "Hentai" | "NSFW"
                )
            })
            .then_some(ext_common::api::ContentRating::Adults),
        genres,
        rating: score.and_then(|score| {
            ext_common::metadata::rating_from_scale(score, 5.0, i32::try_from(votes).ok())
        }),
        stats: manga_stats(doc)?,
        extra_info: [
            ("Nhóm dịch", detail_value(doc, "Chuyển ngữ")),
            ("Tổng số chương", detail_value(doc, "Tổng số chương")),
        ]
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
        description: parse_description(doc),
        genre,
        status: parse_status(detail_status(doc, detail).as_deref()),
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_from_row(row: ElementRef<'_>, base: &Url) -> Option<(i32, SChapter)> {
    let names = selector("td.list-chapter__name a, td:first-child a").ok()?;
    let name_el = row.select(&names).next()?;
    let links = selector("a[href*=\"/chap\"], a[href*=\"/chuong\"], a[href*=\"/chapter\"]").ok()?;
    let link = row.select(&links).next()?;
    let chapter_url = abs_url(base, link, "href");
    if !is_chapter_url(&chapter_url) {
        return None;
    }
    let own = own_text(name_el);
    let name = if own.is_empty() { text(name_el) } else { own };
    let order = row
        .attr("data-order")
        .and_then(|value| value.parse::<i32>().ok())
        .or_else(|| {
            CHAPTER_NUMBER_RE.as_ref().and_then(|re| {
                re.captures(&chapter_url)
                    .and_then(|caps| caps.get(1))
                    .and_then(|group| group.as_str().parse::<i32>().ok())
            })
        })
        .unwrap_or(0);
    let date = selector("td.list-chapter__date, td:last-child")
        .ok()
        .and_then(|dates| row.select(&dates).next())
        .map_or(0, |el| parse_date(&text(el)));
    Some((
        order,
        SChapter {
            url: strip_domain(&chapter_url),
            name,
            date_upload: date,
            ..SChapter::default()
        },
    ))
}

fn parse_chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector(
        "table.list-chapter tbody tr, table.list-chapter__container tbody tr, .chapter-list-inner tr, tr.sort-item",
    )?;
    let mut elements: Vec<ElementRef> = doc.select(&rows).collect();
    if elements.is_empty() {
        let fallback = selector("table tr")?;
        elements = doc.select(&fallback).collect();
    }
    let links = selector("a")?;
    let mut seen = HashSet::new();
    let scanlators: Vec<String> = detail_block(doc, "Chuyển ngữ")
        .into_iter()
        .flat_map(|e| e.select(&links))
        .map(text)
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect();
    let mut chapters: Vec<(i32, SChapter)> = Vec::new();
    for row in elements {
        if let Some(mut pair) = chapter_from_row(row, base) {
            pair.1.scanlators.clone_from(&scanlators);
            pair.1.stats.views = row
                .select(&selector("td.list-chapter__view")?)
                .next()
                .and_then(|e| parse_count(&text(e)));
            chapters.push(pair);
        }
    }
    chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter.0));
    let mut seen = HashSet::new();
    Ok(chapters
        .into_iter()
        .map(|(_, chapter)| chapter)
        .filter(|chapter| seen.insert(chapter.url.clone()))
        .collect())
}

fn parse_date(raw: &str) -> i64 {
    let value = raw.trim();
    let mut parts = value.split('/');
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    if day.len() != 2 || month.len() != 2 || year.len() != 4 {
        return 0;
    }
    let Ok(date) = NaiveDate::parse_from_str(value, "%d/%m/%Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(7 * 3600) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|midnight| offset.from_local_datetime(&midnight).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'@'
                | b'/'
                | b'?'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
                | b'\\'
                | b'^'
                | b'`'
        );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn with_query(base: &str, params: &[(&str, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (name, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&encode_query_component(name));
        url.push('=');
        url.push_str(&encode_query_component(value));
    }
    url
}

fn page_param(page: i32) -> (&'static str, String) {
    ("page", page.to_string())
}

#[async_trait]
impl Source for LuvEvaLand {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_now())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(value) = value
            && let Some(sanitized) = sanitized_base_url(&value)
            && let Ok(mut url) = self.base_url.lock()
        {
            *url = sanitized;
        }
        Ok(self.preferences_now())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .document(format!("{}/truyen-tranh", self.base_url()))
            .await?;
        let items = selector("#total-tab-content .comic-item")?;
        let mut seen = HashSet::new();
        let mangas = doc
            .select(&items)
            .filter_map(|item| popular_manga(item, &base))
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = with_query(
            &format!("{}/danh-sach-chuong-moi-cap-nhat", self.base_url()),
            &[page_param(page)],
        );
        let (doc, base) = self.document(url).await?;
        let items = selector(".home__lg-book .book-vertical__item")?;
        let mut seen = HashSet::new();
        let mangas = doc
            .select(&items)
            .filter_map(|item| latest_manga(item, &base))
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        let next = selector("ul.pagination a[rel=next]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params = vec![page_param(page), ("comic_type", "1".to_owned())];
        if !query.is_empty() {
            params.push(("s", query.to_owned()));
        }
        let url = with_query(&format!("{}/tim-kiem", self.base_url()), &params);
        let (doc, base) = self.document(url).await?;
        let rows = selector("table.book__list tr.book__list-item")?;
        let mut seen = HashSet::new();
        let mangas = doc
            .select(&rows)
            .filter_map(|row| search_manga(row, &base))
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        let next = selector("ul.pagination a[rel=next]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(self.manga_url(&manga)).await?;
        let details = parse_details(&doc, &base, &manga)?;
        let chapters = parse_chapter_list(&doc, &base)?;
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(self.chapter_url(chapter)).await?;
        let images = selector(
            "#view-chapter img, #chapter-content img, .chapter-content img, .reading-content img, .content-chapter img, .box-chapter-content img",
        )?;
        let urls: Vec<String> = doc
            .select(&images)
            .map(|image| {
                let data_src = abs_url(&base, image, "data-src");
                if data_src.is_empty() {
                    abs_url(&base, image, "src")
                } else {
                    data_src
                }
            })
            .filter(|url| !url.is_empty() && !url.starts_with("data:image"))
            .collect();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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

    #[test]
    fn dates_are_read_in_vietnam_time() {
        assert_eq!(parse_date("06/05/2021"), 1_620_234_000_000);
        assert_eq!(parse_date("6/5/2021"), 0);
        assert_eq!(parse_date("not a date"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn thumbnails_lose_the_size_suffix() {
        assert_eq!(
            normalize_thumbnail(Some("https://x.test/a/webqcba-500x750.png".to_owned())).as_deref(),
            Some("https://x.test/a/webqcba.png")
        );
        assert_eq!(
            normalize_thumbnail(Some("https://x.test/a/webqcba.png".to_owned())).as_deref(),
            Some("https://x.test/a/webqcba.png")
        );
        assert_eq!(normalize_thumbnail(None), None);
        assert_eq!(normalize_thumbnail(Some(String::new())), None);
    }

    #[test]
    fn search_urls_follow_the_recorded_parameter_order() {
        let params = vec![page_param(1), ("comic_type", "1".to_owned())];
        assert_eq!(
            with_query("https://x.test/tim-kiem", &params),
            "https://x.test/tim-kiem?page=1&comic_type=1"
        );
        let mut params = params;
        params.push(("s", "love".to_owned()));
        assert_eq!(
            with_query("https://x.test/tim-kiem", &params),
            "https://x.test/tim-kiem?page=1&comic_type=1&s=love"
        );
        assert_eq!(
            with_query("https://x.test/tim-kiem", &[("s", "a b".to_owned())]),
            "https://x.test/tim-kiem?s=a%20b"
        );
    }

    #[test]
    fn custom_base_urls_are_sanitized() {
        assert_eq!(sanitized_base_url("  ").as_deref(), Some(BASE_URL));
        assert_eq!(
            sanitized_base_url("http://example.org:8080/reader/").as_deref(),
            Some("http://example.org:8080")
        );
        assert_eq!(sanitized_base_url("file:///tmp/x"), None);
    }

    #[test]
    fn status_text_maps_to_the_known_values() {
        assert_eq!(parse_status(Some(" Đang tiến hành ")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Hoàn thành")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Truyện Full")), STATUS_COMPLETED);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }
}
