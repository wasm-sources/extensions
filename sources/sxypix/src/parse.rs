use std::sync::LazyLock;

use ext_common::api::{MangasPage, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use url::Url;

use crate::html::{abs_url, attr_or_null, doc_base_url, jsoup_text, parse_selector};

static PAGINATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\btotal:\s*(\d+),\s*gpp:\s*(\d+)").ok());
static DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\((\d{2}\.\d{2}\.\d{4})\) - [^-]+$").ok());

#[derive(Deserialize)]
pub(crate) struct GalleryDto {
    r: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Picture {
    pub id: String,
    pub original_url: String,
    pub medium_url: String,
}

impl Picture {
    pub(crate) fn is_expired(&self, now_ms: i64) -> bool {
        Url::parse(&self.original_url)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.nth(2))
                    .and_then(|expiry| expiry.parse::<i64>().ok())
            })
            .is_none_or(|seconds| seconds.saturating_mul(1000) <= now_ms)
    }
}

impl GalleryDto {
    pub(crate) fn pictures(&self, base: &Url) -> Result<Vec<Picture>, SourceError> {
        let block_selector = parse_selector(".gall_pix_el")?;
        let image_selector = parse_selector("img")?;
        self.r
            .iter()
            .map(|block| {
                let fragment = Html::parse_fragment(block);
                let element = fragment
                    .select(&block_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing gallery picture".to_owned()))?;
                let original_url = src_of(base, element)?;
                let image = element
                    .select(&image_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing picture image".to_owned()))?;
                Ok(Picture {
                    id: element.attr("data-photoid").unwrap_or_default().to_owned(),
                    original_url,
                    medium_url: src_of(base, image)?,
                })
            })
            .collect()
    }
}

fn src_of(base: &Url, element: ElementRef<'_>) -> Result<String, SourceError> {
    attr_or_null(base, element, "data-src")
        .ok_or_else(|| SourceError::Other("missing picture source".to_owned()))
}

pub(crate) struct Gallery {
    pub title: String,
    pub models: Vec<(String, String)>,
    pub hashtags: Vec<(String, String)>,
    pub uploader: Option<(String, String)>,
    pub facts: [Option<String>; 3],
    pub image_host: String,
    pub uploader_id: String,
    pub date_upload: i64,
}

pub(crate) fn parse_gallery(body: &str, response_url: &str) -> Result<Gallery, SourceError> {
    let document = Html::parse_document(body);
    let base = doc_base_url(&document, response_url)?;
    if let Some(notice) = document.select(&parse_selector(".gnf")?).next() {
        return Err(SourceError::Other(jsoup_text(notice)));
    }
    let title = document
        .select(&parse_selector("b.gall_title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing gallery title".to_owned()))?;
    let stats = document.select(&parse_selector(".gall_ipp")?).next();
    let grid = document
        .select(&parse_selector(".gallgrid")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing gallery grid".to_owned()))?;
    Ok(Gallery {
        title: jsoup_text(title),
        models: links_with_name(&base, title, "a.ps_link", "data-subkey")?,
        hashtags: links_with_text(&base, title, "a.hash_link")?,
        uploader: uploader(
            &base,
            document
                .select(&parse_selector(".gall_cp a[href^=\"/u/\"]")?)
                .next(),
        ),
        facts: [
            stat(stats, ".ip_count b")?.map(|count| format!("{count} pix")),
            stat(stats, ".ip_views b")?.map(|count| format!("{count} views")),
            stat(stats, ".like b")?.map(|count| format!("{count} likes")),
        ],
        image_host: grid.attr("data-x").unwrap_or_default().to_owned(),
        uploader_id: grid.attr("data-aid").unwrap_or_default().to_owned(),
        date_upload: document_date(&document),
    })
}

fn links_with_name(
    base: &Url,
    element: ElementRef<'_>,
    css: &str,
    attribute: &str,
) -> Result<Vec<(String, String)>, SourceError> {
    let selector = parse_selector(css)?;
    let mut seen: Vec<String> = Vec::new();
    let mut links = Vec::new();
    for link in element.select(&selector) {
        let name = link.attr(attribute).unwrap_or_default().to_owned();
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        links.push((name, abs_url(base, link, "href")));
    }
    Ok(links)
}

fn links_with_text(
    base: &Url,
    element: ElementRef<'_>,
    css: &str,
) -> Result<Vec<(String, String)>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(element
        .select(&selector)
        .map(|link| {
            let text = jsoup_text(link);
            (
                text.strip_prefix('#').unwrap_or(&text).to_owned(),
                abs_url(base, link, "href"),
            )
        })
        .collect())
}

fn uploader(base: &Url, link: Option<ElementRef<'_>>) -> Option<(String, String)> {
    let link = link?;
    let name = link.select(&Selector::parse(".ip_uname").ok()?).next()?;
    Some((jsoup_text(name), abs_url(base, link, "href")))
}

fn stat(stats: Option<ElementRef<'_>>, css: &str) -> Result<Option<String>, SourceError> {
    let Some(stats) = stats else {
        return Ok(None);
    };
    let selector = parse_selector(css)?;
    Ok(stats.select(&selector).next().map(jsoup_text))
}

fn document_date(document: &Html) -> i64 {
    let title = document_title(document);
    DATE.as_ref()
        .and_then(|re| re.captures(&title))
        .and_then(|captures| captures.get(1))
        .map_or(0, |date| parse_date(date.as_str()))
}

fn document_title(document: &Html) -> String {
    let Ok(selector) = Selector::parse("title") else {
        return String::new();
    };
    document
        .select(&selector)
        .next()
        .map_or_else(String::new, jsoup_text)
}

fn parse_date(date: &str) -> i64 {
    use chrono::{Local, NaiveDate, TimeZone};
    NaiveDate::parse_from_str(date, "%d.%m.%Y")
        .ok()
        .and_then(|parsed| parsed.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

pub(crate) fn parse_listing(
    body: &str,
    response_url: &str,
    page: i32,
) -> Result<MangasPage, SourceError> {
    let document = Html::parse_document(body);
    let base = doc_base_url(&document, response_url)?;
    let link_selector = parse_selector("a")?;
    let caption_selector = parse_selector("meta[itemprop=\"caption\"]")?;
    let cover_selector = parse_selector("img.gall_cover")?;
    let mut mangas = Vec::new();
    for link in document.select(&link_selector) {
        let Some(caption) = link.select(&caption_selector).next() else {
            continue;
        };
        let href = abs_url(&base, link, "href");
        let gallery_id = Url::parse(&href)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.nth(1))
                    .map(str::to_owned)
            })
            .ok_or_else(|| SourceError::Other(format!("invalid gallery link {href}")))?;
        let thumbnail_url = link
            .select(&cover_selector)
            .next()
            .and_then(|image| attr_or_null(&base, image, "data-src"));
        mangas.push(SManga {
            url: gallery_id,
            title: Some(caption.attr("content").unwrap_or_default().to_owned()),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let (total, per_page) = pagination(&document)?;
    Ok(MangasPage {
        mangas,
        has_next_page: i64::from(page) * i64::from(per_page) < i64::from(total),
    })
}

fn pagination(document: &Html) -> Result<(i32, i32), SourceError> {
    let script_selector = parse_selector("script")?;
    let data = document
        .select(&script_selector)
        .find_map(|script| {
            let data: String = script.text().collect();
            PAGINATION
                .as_ref()
                .filter(|re| re.is_match(&data))
                .map(|_| data)
        })
        .ok_or_else(|| SourceError::Other("missing pagination".to_owned()))?;
    let captures = PAGINATION
        .as_ref()
        .and_then(|re| re.captures(&data))
        .ok_or_else(|| SourceError::Other("missing pagination".to_owned()))?;
    let number = |index: usize| {
        captures
            .get(index)
            .and_then(|value| value.as_str().parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("invalid pagination".to_owned()))
    };
    Ok((number(1)?, number(2)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_date_comes_from_the_title_in_dot_order() {
        let document = Html::parse_document(
            "<html><head><title>Set (05.12.2026) - SxyPix.com</title></head></html>",
        );
        assert_eq!(document_date(&document), parse_date("05.12.2026"));
    }

    #[test]
    fn a_title_without_a_date_has_no_upload_date() {
        let document = Html::parse_document("<html><head><title>No date</title></head></html>");
        assert_eq!(document_date(&document), 0);
    }

    #[test]
    fn the_pagination_regex_reads_total_and_page_size() {
        let document = Html::parse_document(
            "<html><body><script>var p = {total:1178, gpp:36};</script></body></html>",
        );
        assert_eq!(pagination(&document).ok(), Some((1178, 36)));
    }

    #[test]
    fn an_expired_signed_url_is_detected_by_its_path_expiry() {
        let picture = Picture {
            id: "photo".to_owned(),
            original_url: "https://x.sxypix.com/pixi/token/1000/s/aid/ghash/photo.jpg".to_owned(),
            medium_url: String::new(),
        };
        assert!(picture.is_expired(1_000_000));
        assert!(!picture.is_expired(999_000));
    }
}
