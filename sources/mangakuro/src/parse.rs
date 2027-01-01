use std::sync::LazyLock;

use chrono::{DateTime, Months, Utc};
use ext_common::api::{Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;

static CHAPTER_ID_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"CHAPTER_ID\s*=\s*(\d+);").ok());

#[derive(Deserialize)]
struct PageListDto {
    #[serde(default)]
    status: bool,
    html: String,
}

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}') {
            pending_space = true;
        } else if !matches!(character, '\u{200B}' | '\u{2060}' | '\u{FEFF}') {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(character);
        }
    }
    out
}

fn abs_url(base: &str, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(String::new, |value| resolve_url(base, value))
}

fn without_domain(base: &str, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(String::new, |value| {
            let resolved = resolve_url(base, value);
            let (origin, path) = split_origin(&resolved);
            if origin.is_empty() {
                resolved
            } else {
                path.to_owned()
            }
        })
}

pub(crate) fn split_origin(url: &str) -> (&str, &str) {
    url.find("://").map_or(("", url), |scheme| {
        let host_start = scheme + 3;
        let end = url[host_start..]
            .find('/')
            .map_or(url.len(), |slash| host_start + slash);
        (&url[..end], &url[end..])
    })
}

fn normalise_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut out = format!("/{}", segments.join("/"));
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_url(base: &str, relative: &str) -> String {
    if relative.contains("://") {
        return percent_decode(relative);
    }
    let (origin, base_path) = split_origin(base);
    if let Some(rest) = relative.strip_prefix("//") {
        let scheme = origin.split("://").next().unwrap_or("https");
        return percent_decode(&format!("{scheme}://{rest}"));
    }
    let base_path = base_path.split('?').next().unwrap_or_default();
    if relative.starts_with('/') {
        return percent_decode(&format!("{origin}{}", normalise_path(relative)));
    }
    if relative.starts_with('#') || relative.starts_with('?') {
        return percent_decode(&format!("{origin}{base_path}{relative}"));
    }
    let directory = base_path
        .rfind('/')
        .map_or("/", |slash| &base_path[..=slash]);
    percent_decode(&format!(
        "{origin}{}",
        normalise_path(&format!("{directory}{relative}"))
    ))
}

fn joined_texts<'a>(
    elements: impl Iterator<Item = ElementRef<'a>>,
    predicate: impl Fn(&str) -> bool,
) -> Option<String> {
    let mut kept: Vec<String> = Vec::new();
    for element in elements {
        let value = text(element);
        if predicate(&value) && !kept.contains(&value) {
            kept.push(value);
        }
    }
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(", "))
    }
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

pub(crate) fn parse_listing(doc: &Html, base: &str) -> Result<Vec<SManga>, SourceError> {
    let item_sel = selector("div.story_item")?;
    let anchor_sel = selector("div.mg_name a")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(anchor) = item.select(&anchor_sel).next() else {
            continue;
        };
        mangas.push(SManga {
            url: without_domain(base, anchor, "href"),
            title: Some(text(anchor)),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

pub(crate) fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc
        .select(&selector("a[title='Last Page']")?)
        .next()
        .is_some())
}

fn info_value_after<'a>(doc: &'a Html, icon: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let div_sel = selector("div")?;
    let icon_sel = selector(icon)?;
    for element in doc.select(&div_sel) {
        if element.select(&icon_sel).next().is_none() {
            continue;
        }
        let Some(sibling) = element.next_siblings().find_map(ElementRef::wrap) else {
            continue;
        };
        if has_class(sibling, "info_value") {
            return Ok(Some(sibling));
        }
    }
    Ok(None)
}

fn parse_status(status: Option<String>) -> i32 {
    const UNKNOWN: i32 = 0;
    const ONGOING: i32 = 1;
    const COMPLETED: i32 = 2;
    const ON_HIATUS: i32 = 4;
    const CANCELLED: i32 = 5;
    let Some(value) = status else {
        return UNKNOWN;
    };
    if value.contains("進行中") {
        ONGOING
    } else if value.contains("完了") {
        COMPLETED
    } else if value.contains("保留") {
        ON_HIATUS
    } else if value.contains("キャンセル") {
        CANCELLED
    } else {
        UNKNOWN
    }
}

pub(crate) fn parse_manga_details(
    doc: &Html,
    base: &str,
    manga: &mut SManga,
) -> Result<(), SourceError> {
    if let Some(title) = doc.select(&selector("div.detail_name > h1")?).next() {
        manga.title = Some(text(title));
    }
    if let Some(value) = info_value_after(doc, ".lnr-user")? {
        let author_sel = selector("a[href*='/authors/']")?;
        let authors = value.select(&author_sel);
        manga.author = joined_texts(authors, |author| author != "未詳" && author != "不明");
    }
    manga.status = parse_status(info_value_after(doc, ".lnr-leaf")?.map(text));
    let genre_sel = selector("div.detail_listInfo a.genres-el")?;
    manga.genre = joined_texts(doc.select(&genre_sel), |_| true);
    manga.description = doc
        .select(&selector(".detail_reviewContent")?)
        .next()
        .map(text);
    if let Some(img) = doc.select(&selector(".detail_avatar img")?).next() {
        manga.thumbnail_url = Some(abs_url(base, img, "src"));
    }
    manga.initialized = true;
    Ok(())
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &str,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("div.chapter_box .item")?;
    let anchor_sel = selector("a.chapter_num")?;
    let date_sel = selector("p.chapter_info:nth-of-type(2)")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(anchor) = item.select(&anchor_sel).next() else {
            continue;
        };
        let raw_name = text(anchor);
        let date = item.select(&date_sel).next().map(text);
        chapters.push(SChapter {
            url: without_domain(base, anchor, "href"),
            name: raw_name
                .strip_prefix('#')
                .unwrap_or(&raw_name)
                .trim()
                .to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_date(date.as_deref(), now),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn chapter_id(doc: &Html) -> Result<Option<String>, SourceError> {
    let script_sel = selector("script")?;
    Ok(doc
        .select(&script_sel)
        .filter(|script| script.text().collect::<String>().contains("CHAPTER_ID"))
        .find_map(|script| {
            CHAPTER_ID_RE
                .as_ref()?
                .captures(&script.text().collect::<String>())
                .and_then(|captures| captures.get(1))
                .map(|id| id.as_str().to_owned())
        }))
}

pub(crate) fn parse_page_list(body: &str, chapter_url: &str) -> Result<Vec<Page>, SourceError> {
    let dto: PageListDto = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid page list response: {error}")))?;
    if !dto.status {
        return Ok(Vec::new());
    }
    let base = chapter_url;
    let doc = Html::parse_fragment(&dto.html);
    let img_sel = selector("div.image_story img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

fn parse_date(date_text: Option<&str>, now: i64) -> i64 {
    let Some(date_text) = date_text else {
        return 0;
    };
    if date_text.contains("昨日") {
        return now - 86_400_000;
    }
    let Some(amount) = leading_number(date_text) else {
        return 0;
    };
    let Some(moment) = DateTime::<Utc>::from_timestamp_millis(now) else {
        return 0;
    };
    let amount = i64::from(amount);
    if date_text.contains('秒') {
        return now.saturating_sub(amount.saturating_mul(1_000));
    }
    if date_text.contains('分') {
        return now.saturating_sub(amount.saturating_mul(60_000));
    }
    if date_text.contains('時') {
        return now.saturating_sub(amount.saturating_mul(3_600_000));
    }
    if date_text.contains('日') {
        return now.saturating_sub(amount.saturating_mul(86_400_000));
    }
    if date_text.contains('週') {
        return now.saturating_sub(amount.saturating_mul(7 * 86_400_000));
    }
    let months = if date_text.contains('月') {
        Months::new(u32::try_from(amount).unwrap_or(u32::MAX))
    } else if date_text.contains('年') {
        Months::new(u32::try_from(amount.saturating_mul(12)).unwrap_or(u32::MAX))
    } else {
        return 0;
    };
    moment
        .naive_utc()
        .checked_sub_months(months)
        .map_or(0, |earlier| earlier.and_utc().timestamp_millis())
}

fn leading_number(text: &str) -> Option<u32> {
    let start = text.find(|character: char| character.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_556_895_123;

    #[test]
    fn relative_dates_are_subtracted_from_now() {
        assert_eq!(parse_date(Some("30秒前"), NOW), NOW - 30_000);
        assert_eq!(parse_date(Some("5分前"), NOW), NOW - 300_000);
        assert_eq!(parse_date(Some("2時間前"), NOW), NOW - 7_200_000);
        assert_eq!(parse_date(Some("3日前"), NOW), NOW - 259_200_000);
        assert_eq!(parse_date(Some("2週間前"), NOW), NOW - 14 * 86_400_000);
        assert_eq!(parse_date(Some("6ヶ月前"), NOW), 1_780_745_695_123);
        assert_eq!(parse_date(Some("昨日"), NOW), NOW - 86_400_000);
    }

    #[test]
    fn unparsable_dates_are_zero() {
        assert_eq!(parse_date(None, NOW), 0);
        assert_eq!(parse_date(Some("更新"), NOW), 0);
        assert_eq!(parse_date(Some("10年前"), NOW), 1_481_024_095_123);
    }

    #[test]
    fn leading_number_takes_the_first_run_of_digits() {
        assert_eq!(leading_number("6ヶ月前"), Some(6));
        assert_eq!(leading_number("12 3"), Some(12));
        assert_eq!(leading_number("更新"), None);
    }
}
