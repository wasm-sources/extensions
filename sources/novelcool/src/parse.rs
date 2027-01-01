use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, raw_text, select_all, select_first, url_without_domain};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const DATE_FORMAT: &str = "%b %e, %Y";
const RECORDING_HOST_OFFSET_SECONDS: i32 = 7 * 60 * 60;
const IMAGES_MARKER: &str = "all_imgs_url: [";

static IMAGE_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"["'](https?://[^"']+)["']"#).ok());
static JS_REDIRECT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"window\.location\.href\s*=\s*["']([^"']+)["']"#).ok());

pub(crate) fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

pub(crate) fn blank_manga(url: String) -> SManga {
    SManga {
        url,
        title: None,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn attr_or_empty(el: ElementRef<'_>, name: &str) -> String {
    el.value().attr(name).unwrap_or_default().to_owned()
}

fn first_attr(scope: ElementRef<'_>, css: &str, name: &str) -> Result<String, SourceError> {
    Ok(select_first(scope, css)?.map_or_else(String::new, |el| attr_or_empty(el, name)))
}

pub(crate) fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let root = doc.root_element();
    let mut mangas = Vec::new();
    for item in select_all(root, ".book-list .book-item")? {
        if select_first(item, ".book-type-novel")?.is_some() {
            continue;
        }
        let title = first_attr(item, ".book-pic", "title")?;
        let href = first_attr(item, "a", "href")?;
        let thumbnail_url = match select_first(item, "img")? {
            Some(img) => image_attr(base, img),
            None => String::new(),
        };
        mangas.push(SManga {
            title: Some(title),
            thumbnail_url: Some(thumbnail_url),
            ..blank_manga(url_without_domain(&href))
        });
    }
    let has_next_page = select_first(root, "div.page-nav a div.next")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn image_attr(base: &Url, img: ElementRef<'_>) -> String {
    if img.value().attr("lazy_url").is_some() {
        abs_url(base, img, "lazy_url")
    } else {
        abs_url(base, img, "src")
    }
}

pub(crate) fn parse_details(
    manga_url: &str,
    doc: &Html,
    base: &Url,
) -> Result<SManga, SourceError> {
    let root = doc.root_element();
    let title = select_first(root, "h1.bookinfo-title")?.ok_or_else(|| missing("title"))?;
    let description = select_first(root, "div.bk-summary-txt")?.map(jsoup_text);
    let genres = match select_first(root, ".bk-cates")? {
        Some(cates) => select_all(cates, ".bk-cate-item a[title]")?
            .into_iter()
            .map(jsoup_text)
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };
    let author = select_first(root, ".bookinfo-author > a")?.map(|el| attr_or_empty(el, "title"));
    let thumbnail_url =
        select_first(root, ".bookinfo-pic-img")?.map(|img| abs_url(base, img, "src"));
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title)),
        author,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        description,
        status: status(root, base)?,
        thumbnail_url,
        ..blank_manga(manga_url.to_owned())
    })
}

fn status(root: ElementRef<'_>, base: &Url) -> Result<i32, SourceError> {
    let Some(link) = select_first(root, ".bk-cate-type1 a")? else {
        return Ok(STATUS_UNKNOWN);
    };
    let href = abs_url(base, link, "href");
    let parsed = Url::parse(&href).map_err(|error| SourceError::Other(format!("url: {error}")))?;
    Ok(
        match parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
        {
            Some("updated.html") => STATUS_ONGOING,
            Some("completed.html") => STATUS_COMPLETED,
            _ => STATUS_UNKNOWN,
        },
    )
}

pub(crate) fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for item in select_all(doc.root_element(), ".chapter-item-list a")? {
        let date_text = select_all(item, ".chapter-item-time")?
            .into_iter()
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(" ");
        chapters.push(SChapter {
            url: url_without_domain(&attr_or_empty(item, "href")),
            name: attr_or_empty(item, "title"),
            date_upload: parse_date(&date_text),
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(RECORDING_HOST_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |local| local.with_timezone(&Utc).timestamp_millis())
}

pub(crate) fn single_page_options(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let Some(nav) = select_first(doc.root_element(), ".mangaread-pagenav > .sl-page")? else {
        return Ok(Vec::new());
    };
    Ok(select_all(nav, "option")?
        .into_iter()
        .enumerate()
        .map(|(index, option)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: attr_or_empty(option, "value"),
            image_url: None,
            music_key: None,
        })
        .collect())
}

pub(crate) fn script_containing(doc: &Html, marker: &str) -> Result<Option<String>, SourceError> {
    Ok(select_all(doc.root_element(), "script")?
        .into_iter()
        .map(raw_text)
        .find(|text| text.contains(marker)))
}

pub(crate) fn image_urls(script: &str) -> Vec<String> {
    let array = before(after(script, IMAGES_MARKER), "]");
    let Some(re) = IMAGE_URL_RE.as_ref() else {
        return Vec::new();
    };
    re.captures_iter(array)
        .filter_map(|caps| caps.get(1))
        .map(|matched| matched.as_str().replace("\\/", "/"))
        .collect()
}

pub(crate) fn redirect_target(script: &str) -> Option<String> {
    JS_REDIRECT_RE
        .as_ref()?
        .captures(script)?
        .get(1)
        .map(|matched| matched.as_str().to_owned())
}

fn after<'a>(text: &'a str, marker: &str) -> &'a str {
    text.find(marker)
        .map_or(text, |index| &text[index + marker.len()..])
}

fn before<'a>(text: &'a str, marker: &str) -> &'a str {
    text.find(marker).map_or(text, |index| &text[..index])
}

pub(crate) fn image_page(index: usize, url: String) -> Page {
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(url),
        music_key: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_read_in_the_recording_zone() {
        assert_eq!(parse_date("Sep 27, 2023"), 1_695_747_600_000);
        assert_eq!(parse_date("Jan 5, 2022"), parse_date("Jan  5, 2022"));
        assert_eq!(parse_date("someday"), 0);
    }

    #[test]
    fn image_urls_come_from_the_array_only() {
        let script = r#"var x = 1; all_imgs_url: ["https://a.test/1.jpg", 'https://b.test/2.png'], other: "https://c.test/3.jpg""#;
        assert_eq!(
            image_urls(script),
            vec!["https://a.test/1.jpg", "https://b.test/2.png"]
        );
    }

    #[test]
    fn redirects_are_read_from_the_location_script() {
        let script = "window.location.href = 'https://next.test/x';";
        assert_eq!(
            redirect_target(script).as_deref(),
            Some("https://next.test/x")
        );
    }
}
