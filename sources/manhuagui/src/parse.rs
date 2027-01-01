use std::sync::LazyLock;

use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

use crate::lz::decompress_from_base64;
use crate::unpack::unpack;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]+").ok());
static PACKED_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"window\[".*?"\](\(.*\)\s*\{[\s\S]+\}\s*\(.*\))"#).ok());
static PACKED_CONTENT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"['"]([0-9A-Za-z+/=]+)['"]\[['"].*?['"]]\(['"].*?['"]\)"#).ok());
static SINGLE_QUOTE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\\'").ok());
static BLOCK_CC_ARG_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\{.*\}").ok());

#[derive(Deserialize)]
pub(crate) struct Sl {
    pub e: Option<i64>,
    pub m: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Comic {
    pub files: Option<Vec<String>>,
    pub path: Option<String>,
    pub sl: Option<Sl>,
}

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    normalise(&el.text().collect::<String>())
}

pub(crate) fn normalise(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut space = false;
    for ch in raw.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{a0}') {
            space = !out.is_empty();
            continue;
        }
        if is_invisible(ch) {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    out
}

fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
    )
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    normalise(&el.text().collect::<String>())
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    base.join(value).ok().map(Into::into)
}

fn base_manga(url: String, title: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn manga_from_element(el: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let cover_sel = parse_selector("a.bcover")?;
    let img_sel = parse_selector("img")?;
    let Some(cover) = el.select(&cover_sel).next() else {
        return Ok(base_manga(String::new(), String::new(), None));
    };
    let url = cover.attr("href").unwrap_or("").to_owned();
    let title = cover.attr("title").unwrap_or("").to_owned();
    let thumbnail_url = cover.select(&img_sel).next().and_then(|img| {
        if img.attr("src").is_some() {
            abs_url(base, img, "src")
        } else {
            abs_url(base, img, "data-src")
        }
    });
    Ok(base_manga(url, title, thumbnail_url))
}

fn search_manga_from_element(el: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let detail_sel = parse_selector("div.book-detail")?;
    let link_sel = parse_selector("dl > dt > a")?;
    let cover_sel = parse_selector("div.book-cover > a.bcover > img")?;
    let mut manga = base_manga(String::new(), String::new(), None);
    if let Some(detail) = el.select(&detail_sel).next()
        && let Some(link) = detail.select(&link_sel).next()
    {
        link.attr("href").unwrap_or("").clone_into(&mut manga.url);
        manga.title = Some(link.attr("title").unwrap_or("").to_owned());
    }
    manga.thumbnail_url = el
        .select(&cover_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    Ok(manga)
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<(Vec<SManga>, bool), SourceError> {
    let item_sel = parse_selector("ul#contList > li")?;
    let next_sel = parse_selector("span.current + a")?;
    let mut mangas = Vec::new();
    for el in doc.select(&item_sel) {
        mangas.push(manga_from_element(el, base)?);
    }
    Ok((mangas, doc.select(&next_sel).next().is_some()))
}

pub(crate) fn parse_search(doc: &Html, base: &Url) -> Result<(Vec<SManga>, bool), SourceError> {
    let item_sel = parse_selector("div.book-result > ul > li")?;
    let next_sel = parse_selector("span.current + a")?;
    let mut mangas = Vec::new();
    for el in doc.select(&item_sel) {
        mangas.push(search_manga_from_element(el, base)?);
    }
    Ok((mangas, doc.select(&next_sel).next().is_some()))
}

pub(crate) fn parse_rank(doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let item_sel = parse_selector("td.rank-title")?;
    let link_sel = parse_selector("a")?;
    let mut mangas = Vec::new();
    for el in doc.select(&item_sel) {
        let link = el.select(&link_sel).next();
        mangas.push(base_manga(
            link.and_then(|link| link.attr("href"))
                .unwrap_or("")
                .to_owned(),
            link.map_or_default(jsoup_text),
            None,
        ));
    }
    Ok(mangas)
}

fn span_links(doc: &Html, needles: &[&str]) -> Result<Vec<String>, SourceError> {
    let span_sel = parse_selector("span")?;
    let mut out = Vec::new();
    for span in doc.select(&span_sel) {
        let span_text = jsoup_text(span);
        if !needles.iter().any(|needle| span_text.contains(needle)) {
            continue;
        }
        for child in span.children() {
            let Some(element) = child.value().as_element() else {
                continue;
            };
            if element.name() != "a" {
                continue;
            }
            if let Some(link) = ElementRef::wrap(child) {
                out.push(jsoup_text(link));
            }
        }
    }
    Ok(out)
}

fn span_links_text(doc: &Html, needles: &[&str]) -> Result<String, SourceError> {
    let mut text = span_links(doc, needles)?.join(" ");
    text.replace(' ', ", ").trim().clone_into(&mut text);
    Ok(text)
}

pub(crate) fn manga_url(doc: &Html) -> Option<String> {
    let sel =
        parse_selector("div.book-detail > ul.detail-list > li.status > span > a.blue").ok()?;
    doc.select(&sel)
        .next()
        .and_then(|el| el.attr("href"))
        .map(str::to_owned)
}

pub(crate) fn apply_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let title_sel = parse_selector("div.book-title > h1:nth-child(1)")?;
    let intro_sel = parse_selector("div#intro-all")?;
    let cover_sel = parse_selector("p.hcover > img")?;
    let status_sel = parse_selector("div.book-detail > ul.detail-list > li.status > span > span")?;
    manga.title = Some(doc.select(&title_sel).next().map_or_default(jsoup_text));
    manga.description = Some(doc.select(&intro_sel).next().map_or_default(jsoup_text));
    manga.thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    manga.author = Some(span_links_text(doc, &["漫画作者", "漫畫作者"])?);
    manga.genre = Some(span_links_text(doc, &["漫画剧情", "漫畫劇情"])?);
    manga.status = match doc.select(&status_sel).next().map(jsoup_text).as_deref() {
        Some("连载中" | "連載中") => STATUS_ONGOING,
        Some("已完结" | "已完結") => STATUS_COMPLETED,
        _ => 0,
    };
    manga.initialized = true;
    Ok(())
}

fn parse_date(text: &str) -> i64 {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").map_or(0, |date| {
        date.and_hms_opt(0, 0, 0).map_or(0, |time| {
            Local
                .from_local_datetime(&time)
                .earliest()
                .map_or(0, |local| local.timestamp_millis())
        })
    })
}

pub(crate) fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let section_sel = parse_selector("[id^=\"chapter-list-\"]")?;
    let ul_sel = parse_selector("ul")?;
    let link_sel = parse_selector("li > a.status0")?;
    let span_sel = parse_selector("span")?;
    let date_sel =
        parse_selector("div.book-detail > ul.detail-list > li.status > span > span.red")?;
    let latest = manga_url(doc);
    let mut chapters = Vec::new();
    for section in doc.select(&section_sel) {
        let mut lists: Vec<ElementRef<'_>> = section.select(&ul_sel).collect();
        lists.reverse();
        for list in lists {
            for link in list.select(&link_sel) {
                let url = link.attr("href").unwrap_or("").to_owned();
                let title = link.attr("title").unwrap_or("");
                let name = if title.is_empty() {
                    link.select(&span_sel).next().map_or_default(own_text)
                } else {
                    title.to_owned()
                };
                let date_upload = if latest.as_deref() == Some(url.as_str()) {
                    doc.select(&date_sel)
                        .next_back()
                        .map_or(0, |el| parse_date(&jsoup_text(el)))
                } else {
                    0
                };
                chapters.push(SChapter {
                    url,
                    name,
                    chapter_number: -1.0,
                    scanlator: None,
                    date_upload,
                    memo: Map::new(),
                    ..Default::default()
                });
            }
        }
    }
    Ok(chapters)
}

pub(crate) fn bid(url: &str) -> Option<String> {
    NUMBER_RE
        .as_ref()?
        .find(url)
        .map(|found| found.as_str().to_owned())
}

fn decode_image_json(html: &str) -> Result<Comic, SourceError> {
    let packed_re = PACKED_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("Failed to find image code".to_owned()))?;
    let code = packed_re
        .captures(html)
        .and_then(|captures| captures.get(1))
        .map(|found| found.as_str().to_owned())
        .ok_or_else(|| SourceError::Other("Failed to find image code".to_owned()))?;
    let content_re = PACKED_CONTENT_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("Failed to find image code".to_owned()))?;
    let code = content_re
        .replace_all(&code, |captures: &regex::Captures<'_>| {
            let lzs = captures.get(1).map_or("", |found| found.as_str());
            format!("'{}'.split('|')", decompress_from_base64(lzs))
        })
        .into_owned();
    let code = SINGLE_QUOTE_RE.as_ref().map_or_else(
        || code.clone(),
        |re| re.replace_all(&code, "-").into_owned(),
    );
    let decoded = unpack(&code);
    let block_re = BLOCK_CC_ARG_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("Failed to extract JSON from parsed code".to_owned()))?;
    let json = block_re
        .find(&decoded)
        .map(|found| found.as_str())
        .ok_or_else(|| SourceError::Other("Failed to extract JSON from parsed code".to_owned()))?;
    serde_json::from_str(json).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn parse_pages(html: &str, image_server: &str) -> Result<Vec<Page>, SourceError> {
    let comic = decode_image_json(html)?;
    let path = comic.path.unwrap_or_default();
    let e = comic.sl.as_ref().and_then(|sl| sl.e).unwrap_or(0);
    let m = comic
        .sl
        .as_ref()
        .and_then(|sl| sl.m.clone())
        .unwrap_or_default();
    Ok(comic
        .files
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, file)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(format!("{image_server}{path}{file}?e={e}&m={m}")),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_ascii_whitespace_only() {
        assert_eq!(normalise("  a \n\t b  "), "a b");
        assert_eq!(normalise("a\u{3000}b"), "a\u{3000}b");
    }

    #[test]
    fn parses_dates_in_the_local_zone() {
        assert_eq!(parse_date("2021-08-21"), 1_629_478_800_000);
        assert_eq!(parse_date("nonsense"), 0);
    }

    #[test]
    fn reads_the_gallery_id() {
        assert_eq!(bid("/comic/19430/585116.html").as_deref(), Some("19430"));
        assert_eq!(bid("/zzzz-missing/"), None);
    }
}
