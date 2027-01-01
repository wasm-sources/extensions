use ext_common::api::{SChapter, SManga};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::MANGA_LIST_NAME;

fn selector(css: &str) -> Result<Selector, ext_common::api::SourceError> {
    Selector::parse(css).map_err(|error| {
        ext_common::api::SourceError::Other(format!("invalid selector {css}: {error}"))
    })
}

pub(crate) fn document_base(
    doc: &Html,
    response_url: &str,
) -> Result<Url, ext_common::api::SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| ext_common::api::SourceError::Other(format!("invalid URL: {error}")))?;
    let base = doc
        .select(&selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| url.join(href).ok());
    Ok(base.unwrap_or(url))
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn absolute(element: ElementRef<'_>, attribute: &str, base: &Url) -> Option<String> {
    let value = element.attr(attribute)?.trim();
    if value.is_empty() {
        return None;
    }
    if Url::parse(value).is_ok() {
        return Some(value.to_owned());
    }
    base.join(value).ok().map(Into::into)
}

fn decode_path(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    percent_decode_str(parsed.path())
        .decode_utf8_lossy()
        .into_owned()
}

pub(crate) fn decoded_segments(url: &Url) -> Vec<String> {
    url.path_segments().map_or_else(Vec::new, |segments| {
        segments
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
            .collect()
    })
}

pub(crate) fn parse_manga_list(
    doc: &Html,
    base: &Url,
) -> Result<Vec<SManga>, ext_common::api::SourceError> {
    let items = selector("figure.manga-cover-item")?;
    let link_selector = selector("figcaption a")?;
    let image_selector = selector("img")?;
    doc.select(&items)
        .map(|item| {
            let link = item.select(&link_selector).next().ok_or_else(|| {
                ext_common::api::SourceError::Other("missing title link".to_owned())
            })?;
            let href = absolute(link, "href", base).unwrap_or_default();
            Ok(SManga {
                url: decode_path(&href),
                title: Some(text(link)),
                thumbnail_url: item
                    .select(&image_selector)
                    .next()
                    .and_then(|image| absolute(image, "src", base)),
                ..SManga::default()
            })
        })
        .collect()
}

pub(crate) fn chapter_url(link: &str) -> String {
    Url::parse(link).map_or_else(|_| link.to_owned(), |url| url.path().to_owned())
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
) -> Result<Vec<ext_common::api::Page>, ext_common::api::SourceError> {
    let images = selector(".entry-content img[src]")?;
    Ok(doc
        .select(&images)
        .filter(|image| {
            !image
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|ancestor| {
                    ancestor.attr("class").is_some_and(|classes| {
                        classes
                            .split_whitespace()
                            .any(|class| class == "manga-d-related-grid")
                    })
                })
        })
        .enumerate()
        .filter_map(|(index, image)| {
            let url = absolute(image, "src", base)?;
            Some(ext_common::api::Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.replacen("http://", "https://", 1)),
                music_key: None,
            })
        })
        .collect())
}

pub(crate) fn series_path(link: &str) -> String {
    let segments = Url::parse(link)
        .ok()
        .map_or_else(Vec::new, |url| decoded_segments(&url));
    match segments.get(1) {
        Some(slug) => format!("/category/{MANGA_LIST_NAME}/{slug}/"),
        None => String::new(),
    }
}

pub(crate) fn chapter_from_dto(date_gmt: &str, rendered: &str, link: &str) -> SChapter {
    SChapter {
        url: chapter_url(link),
        name: unescape(rendered),
        date_upload: parse_date(date_gmt),
        ..SChapter::default()
    }
}

fn parse_date(raw: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M"))
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let after = &rest[position + 1..];
        let Some(end) = after.find(';') else {
            out.push_str(&rest[position..]);
            return out;
        };
        let entity = &after[..end];
        if let Some(decoded) = decode_entity(entity) {
            out.push_str(&decoded);
            rest = &after[end + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(code).map(String::from);
    }
    let character = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "laquo" => '«',
        "raquo" => '»',
        "middot" => '·',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "times" => '×',
        _ => return None,
    };
    Some(character.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_paths_and_keeps_link_paths_encoded() {
        let href = "https://manga-d.com/category/%e0%b8%a3%e0%b8%b2%e0%b8%a2/2-5/";
        assert_eq!(decode_path(href), "/category/ราย/2-5/");
        assert_eq!(
            chapter_url("https://manga-d.com/category/%e0%b8%a3%e0%b8%b2/2-5/ep-1/"),
            "/category/%e0%b8%a3%e0%b8%b2/2-5/ep-1/"
        );
    }

    #[test]
    fn parses_local_post_dates_as_utc() {
        assert_eq!(parse_date("2025-12-22T02:16:00"), 1_766_369_760_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn unescapes_the_html_entities_in_titles() {
        assert_eq!(unescape("Tom &amp; Jerry &#039;x&#039;"), "Tom & Jerry 'x'");
        assert_eq!(unescape("100&#37;"), "100%");
    }

    const MANGA_LIST_NAME_ESCAPED: &str = "%e0%b8%a3%e0%b8%b2%e0%b8%a2%e0%b8%8a%e0%b8%b7%e0%b9%88%e0%b8%ad%e0%b8%a1%e0%b8%b1%e0%b8%87%e0%b8%87%e0%b8%b0";

    #[test]
    fn a_chapters_series_is_its_category_entry() {
        let link = format!("https://manga-d.com/{MANGA_LIST_NAME_ESCAPED}");
        assert_eq!(
            series_path(&format!("{link}/2-5/ep-1/")),
            "/category/รายชื่อมังงะ/2-5/"
        );
    }

    #[test]
    fn ignores_images_in_the_related_grid() {
        let doc = Html::parse_document(
            r#"<div class="entry-content">
                 <img src="https://img.example/1.jpg">
                 <div class="manga-d-related-grid"><img src="https://img.example/related.jpg"></div>
                 <img src="http://img.example/2.jpg">
               </div>"#,
        );
        let base = Url::parse("https://manga-d.com/x/").unwrap();
        let pages = parse_pages(&doc, &base).unwrap();
        assert_eq!(
            pages
                .iter()
                .map(|page| page.image_url.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["https://img.example/1.jpg", "https://img.example/2.jpg"]
        );
    }
}
