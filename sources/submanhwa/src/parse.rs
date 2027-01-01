use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    ContentRating, MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy,
};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

const SITE_OFFSET_SECS: i32 = 7 * 3600;
const CLOCK_PREFIX: &str = "🕒 ";
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static ALT_DELIMITER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[|/•,;]").ok());

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub html: String,
    #[serde(rename = "mas")]
    pub has_next: bool,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(format!("selector {css}: {error:?}")))
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn element_text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.to_string()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn strip_origin(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn select_all<'a>(scope: ElementRef<'a>, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let sel = selector(css)?;
    Ok(scope.select(&sel).collect())
}

fn first<'a>(scope: ElementRef<'a>, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let sel = selector(css)?;
    Ok(scope.select(&sel).next())
}

fn required<'a>(scope: ElementRef<'a>, css: &str) -> Result<ElementRef<'a>, SourceError> {
    first(scope, css)?.ok_or_else(|| SourceError::Other(format!("missing element {css}")))
}

fn texts(scope: ElementRef<'_>, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(select_all(scope, css)?
        .into_iter()
        .map(element_text)
        .collect())
}

pub(crate) fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for element in select_all(root, ".series-card")? {
        mangas.push(SManga {
            title: Some(element_text(required(element, ".series-title")?)),
            url: strip_origin(&abs_url(base, required(element, "a")?, "href")),
            thumbnail_url: Some(abs_url(base, required(element, "img")?, "src")),
            ..SManga::default()
        });
    }
    let has_next_page = first(root, "li a[rel=next]")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_latest(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for element in select_all(doc.root_element(), "a.up-card")? {
        let href = abs_url(base, element, "href");
        if href.trim().is_empty() {
            continue;
        }
        let img = first(element, "img")?;
        let thumbnail_url = img.and_then(|el| {
            let src = el
                .value()
                .attr("data-src")
                .filter(|v| !v.is_empty())
                .or_else(|| el.value().attr("src").filter(|v| !v.is_empty()))?;
            Some(base.join(src).map_or_else(|_| src.to_owned(), String::from))
        });
        mangas.push(SManga {
            title: Some(element_text(required(element, "div.up-title")?)),
            url: strip_origin(&href),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn parse_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for element in select_all(root, "a.lib-card")? {
        mangas.push(SManga {
            title: Some(element_text(required(element, ".lib-title")?)),
            url: strip_origin(&abs_url(base, element, "href")),
            thumbnail_url: first(element, "img")?.map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let has_next_page = first(root, ".lib-pages a[aria-label=Siguiente]")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title = element_text(required(root, ".sr-info > h1")?);
    let thumbnail_url = first(root, "img.sr-cover")?.map(|img| abs_url(base, img, "src"));
    let info = first(root, ".sr-info")?;
    let meta = match info {
        Some(info) => first(info, ".sr-meta")?,
        None => None,
    };
    let mut alt_titles = Vec::new();
    let mut md = ext_common::markdown::MarkdownDescription::default();
    if let Some(info) = info {
        let stats = texts(info, ".sr-stats .sr-stat")?;
        for stat in &stats {
            md.info(stat);
        }
    }
    if let Some(summary) = first(root, ".sr-summary > p")? {
        let summary_text = element_text(summary);
        if !summary_text.is_empty() {
            md.description_text(&summary_text);
        }
    }
    if let Some(info) = info
        && let Some(alt) = first(info, ".sr-alt")?
    {
        let alts: Vec<String> = split_alt_names(&element_text(alt))
            .into_iter()
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .collect();
        if !alts.is_empty() {
            md.alt_titles(&alts, "Nombres alternativos");
            alt_titles = alts;
        }
    }
    let description = md.build();
    let genres = match info {
        Some(info) => texts(info, ".sr-badge.type, .sr-cat, .sr-tag")?,
        None => Vec::new(),
    };
    let content_rating = match info {
        Some(info) => first(info, ".sr-badge.type")?.and_then(|el| {
            let text = element_text(el);
            if text.contains('🔞') {
                Some(ContentRating::Adults)
            } else if text.contains("+15") {
                Some(ContentRating::Teen)
            } else {
                None
            }
        }),
        None => None,
    };
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        author: credit(meta, "Autor(es)")?,
        artist: credit(meta, "Artist(s)")?,
        description,
        genres: genres.clone(),
        alt_titles,
        original_language: info
            .and_then(|i| first(i, ".sr-badge.type").ok().flatten())
            .map(element_text)
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status: status_code(info)?,
        content_rating,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn split_alt_names(raw: &str) -> Vec<String> {
    ALT_DELIMITER.as_ref().map_or_else(
        || vec![raw.to_owned()],
        |regex| regex.split(raw).map(str::to_owned).collect(),
    )
}

fn status_code(info: Option<ElementRef<'_>>) -> Result<i32, SourceError> {
    let Some(info) = info else {
        return Ok(STATUS_UNKNOWN);
    };
    if first(info, ".ongoing")?.is_some() {
        Ok(STATUS_ONGOING)
    } else if first(info, ".ended")?.is_some() {
        Ok(STATUS_COMPLETED)
    } else {
        Ok(STATUS_UNKNOWN)
    }
}

fn credit(meta: Option<ElementRef<'_>>, label: &str) -> Result<Option<String>, SourceError> {
    let Some(meta) = meta else {
        return Ok(None);
    };
    let wanted = label.to_lowercase();
    let mut names = Vec::new();
    for dt in select_all(meta, "dt")? {
        if !element_text(dt).to_lowercase().contains(&wanted) {
            continue;
        }
        let Some(dd) = dt.next_siblings().find_map(ElementRef::wrap) else {
            continue;
        };
        if dd.value().name() == "dd" {
            names.extend(texts(dd, "a")?);
        }
    }
    Ok(Some(names.join(", ")))
}

pub(crate) fn manga_id(doc: &Html) -> Option<String> {
    doc.root_element()
        .select(&Selector::parse("#item-rating").ok()?)
        .next()
        .and_then(|element| element.value().attr("data-item"))
        .map(str::to_owned)
}

pub(crate) fn parse_chapters(html: &str, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let fragment = Html::parse_fragment(html);
    let mut chapters = Vec::new();
    for element in select_all(fragment.root_element(), "[id^=chapter-card]")? {
        let link = required(element, "a.lc-t")?;
        let date_text = first(element, ".lc-d")?.map(own_text);
        let date = date_text
            .as_deref()
            .map(|text| text.strip_prefix(CLOCK_PREFIX).unwrap_or(text));
        chapters.push(SChapter {
            url: strip_origin(&abs_url(base, link, "href")),
            name: element_text(link),
            chapter_number: -1.0,
            date_upload: parse_chapter_date(date.unwrap_or_default()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let mut pages = Vec::new();
    for (index, image) in select_all(doc.root_element(), "#all img")?
        .into_iter()
        .enumerate()
    {
        let attr = if image.value().attr("data-src").is_some() {
            "data-src"
        } else {
            "src"
        };
        pages.push(Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, image, attr)),
            music_key: None,
        });
    }
    Ok(pages)
}

fn month_number(name: &str) -> Option<u32> {
    let stem = name.strip_suffix('.')?;
    MONTHS
        .iter()
        .position(|month| month.eq_ignore_ascii_case(stem))
        .and_then(|index| u32::try_from(index + 1).ok())
}

pub(crate) fn parse_chapter_date(raw: &str) -> i64 {
    let mut parts = raw.split_whitespace();
    let (Some(day), Some(month), Some(year), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return 0;
    };
    let (Ok(day), Some(month), Ok(year)) =
        (day.parse::<u32>(), month_number(month), year.parse::<i32>())
    else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SITE_OFFSET_SECS) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| offset.from_local_datetime(&midnight).single())
        .map_or(0, |start| start.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_midnight_in_the_recorder_zone() {
        assert_eq!(parse_chapter_date("10 Dec. 2026"), 1_796_835_600_000);
        assert_eq!(parse_chapter_date("10 Dec 2026"), 0);
        assert_eq!(parse_chapter_date("10 Foo. 2026"), 0);
    }

    #[test]
    fn alt_names_split_on_the_site_delimiters() {
        assert_eq!(split_alt_names("A | B/C"), vec!["A ", " B", "C"]);
    }
}
