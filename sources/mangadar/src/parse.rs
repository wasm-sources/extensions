use std::collections::HashSet;

use ego_tree::NodeRef;
use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Value;
use url::Url;

use crate::dto::SearchResponse;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const ONGOING_TEXT: &str = "مستمر";
const COMPLETED_TEXT: &str = "مكتمل";
const AUTHOR_LABEL: &str = "المؤلف";
const ARTIST_LABEL: &str = "الرسام";
const CHAPTER_PREFIX: &str = "الفصل ";
const BASE_URL: &str = "https://mangadar.com";

pub(crate) fn listing(body: &str, base: &Url) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(body);
    let anchors = selector(r#"a[href*="/manga/"]"#)?;
    let mut seen = HashSet::new();
    let mangas = doc
        .select(&anchors)
        .filter_map(|anchor| listing_entry(anchor, base))
        .filter(|manga| seen.insert(manga.url.clone()))
        .collect();
    let next = selector(r#"a.next, a[rel="next"]"#)?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn listing_entry(anchor: ElementRef, base: &Url) -> Option<SManga> {
    let href = anchor.value().attr("href")?;
    let url = base.join(href).ok()?;
    let segments: Vec<&str> = url
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .collect();
    let ["manga", slug] = segments.as_slice() else {
        return None;
    };
    if slug.is_empty() || *slug == "page" {
        return None;
    }
    let alt = find_attr(anchor, "img", "alt").unwrap_or_default();
    let title = if alt.trim().is_empty() {
        joined_text(anchor, "h3, h4, .font-semibold")
    } else {
        alt
    };
    if title.trim().is_empty() {
        return None;
    }
    Some(SManga {
        url: (*slug).to_owned(),
        title: Some(title),
        thumbnail_url: image_url(anchor, base),
        ..SManga::default()
    })
}

fn image_url(root: ElementRef, base: &Url) -> Option<String> {
    let images = selector("img").ok()?;
    let from_src = root
        .select(&images)
        .find_map(|img| img.value().attr("src").and_then(|src| base.join(src).ok()));
    from_src
        .or_else(|| {
            root.select(&images).find_map(|img| {
                img.value()
                    .attr("data-src")
                    .and_then(|src| base.join(src).ok())
            })
        })
        .map(String::from)
}

pub(crate) fn details(body: &str) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let description = first_content(root, r#"meta[name="description"]"#)?;
    let description = if description.trim().is_empty() {
        joined_text(root, "p.text-neutral-400")
    } else {
        description
    };
    let text = visible_text(root);
    let status = if text.contains(ONGOING_TEXT) {
        STATUS_ONGOING
    } else if text.contains(COMPLETED_TEXT) {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };
    let genres = genre_names(root)?;
    let (author, artist) = info_rows(root)?;
    Ok(SManga {
        title: Some(joined_text(root, "h1")),
        description: Some(description),
        status,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        author,
        artist,
        thumbnail_url: Some(first_content(root, r#"meta[property="og:image"]"#)?),
        ..SManga::default()
    })
}

fn genre_names(root: ElementRef) -> Result<Vec<String>, SourceError> {
    let genres = selector(r#"a[href*="/genre/"]"#)?;
    let mut names: Vec<String> = Vec::new();
    for genre in root.select(&genres) {
        let text = element_text(genre);
        if !names.contains(&text) {
            names.push(text);
        }
    }
    Ok(names)
}

fn info_rows(root: ElementRef) -> Result<(Option<String>, Option<String>), SourceError> {
    let rows = selector("aside div:has(> span)")?;
    let spans = selector("span")?;
    let mut author = None;
    let mut artist = None;
    for row in root.select(&rows) {
        let pieces: Vec<ElementRef> = row.select(&spans).collect();
        let [label, value, ..] = pieces.as_slice() else {
            continue;
        };
        let label = element_text(*label);
        if label.contains(AUTHOR_LABEL) {
            author = Some(element_text(*value));
        } else if label.contains(ARTIST_LABEL) {
            artist = Some(element_text(*value));
        }
    }
    Ok((author, artist))
}

pub(crate) fn chapters(body: &str) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_document(body);
    let containers = selector("div[x-data]")?;
    for container in doc.select(&containers) {
        let Some(x_data) = container.value().attr("x-data") else {
            continue;
        };
        let Some(rows) = rows_json(x_data) else {
            continue;
        };
        return parse_rows(rows);
    }
    Ok(Vec::new())
}

fn rows_json(x_data: &str) -> Option<&str> {
    let rows_start = x_data.find("rows:")?;
    let bracket_start = rows_start + x_data.get(rows_start..)?.find('[')?;
    let bracket_end = matching_bracket(x_data, bracket_start)?;
    x_data.get(bracket_start..=bracket_end)
}

fn matching_bracket(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, byte) in text.as_bytes().iter().enumerate().skip(start) {
        match byte {
            b'[' => depth += 1,
            b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_rows(rows_json: &str) -> Result<Vec<SChapter>, SourceError> {
    let rows: Vec<Value> = serde_json::from_str(rows_json)
        .map_err(|error| SourceError::Other(format!("invalid chapter rows: {error}")))?;
    Ok(rows.iter().filter_map(chapter_from_row).collect())
}

fn chapter_from_row(row: &Value) -> Option<SChapter> {
    let Value::Array(cells) = row else {
        return None;
    };
    let [_, number, url, timestamp, ..] = cells.as_slice() else {
        return None;
    };
    let number = primitive_text(number).unwrap_or_default();
    let url = primitive_text(url).unwrap_or_default();
    if url.trim().is_empty() {
        return None;
    }
    let timestamp = primitive_text(timestamp)
        .and_then(|text| text.parse::<i64>().ok())
        .unwrap_or(0);
    Some(SChapter {
        url: url.strip_prefix(BASE_URL).unwrap_or(&url).to_owned(),
        name: format!("{CHAPTER_PREFIX}{number}"),
        chapter_number: number.parse::<f32>().unwrap_or(0.0),
        date_upload: timestamp.saturating_mul(1000),
        ..SChapter::default()
    })
}

fn primitive_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

pub(crate) fn pages(body: &str) -> Result<Vec<Page>, SourceError> {
    let doc = Html::parse_document(body);
    let images = selector(".reader-page img")?;
    Ok(doc
        .select(&images)
        .enumerate()
        .map(|(index, img)| {
            let src = img.value().attr("src").unwrap_or_default();
            let image = if src.is_empty() {
                img.value().attr("data-src").unwrap_or_default()
            } else {
                src
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.to_owned()),
                music_key: None,
            }
        })
        .collect())
}

pub(crate) fn search_results(body: &[u8]) -> Result<MangasPage, SourceError> {
    let result: SearchResponse = serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("invalid search JSON: {error}")))?;
    let mangas = result
        .data
        .iter()
        .map(|item| {
            let url =
                Url::parse(&item.url).map_err(|error| SourceError::Other(error.to_string()))?;
            let slug = url
                .path_segments()
                .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
                .ok_or_else(|| SourceError::Other("search result without a slug".to_owned()))?;
            Ok(SManga {
                url: slug.to_owned(),
                title: Some(item.title.clone()),
                thumbnail_url: Some(item.cover.clone()),
                ..SManga::default()
            })
        })
        .collect::<Result<Vec<_>, SourceError>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(format!("selector {css}: {error:?}")))
}

fn first_content(root: ElementRef, css: &str) -> Result<String, SourceError> {
    let meta = selector(css)?;
    Ok(root
        .select(&meta)
        .find_map(|element| element.value().attr("content"))
        .unwrap_or_default()
        .to_owned())
}

fn find_attr(root: ElementRef, css: &str, attr: &str) -> Option<String> {
    let found = selector(css).ok()?;
    root.select(&found)
        .find_map(|element| element.value().attr(attr))
        .map(str::to_owned)
}

fn joined_text(root: ElementRef, css: &str) -> String {
    let Ok(found) = selector(css) else {
        return String::new();
    };
    let parts: Vec<String> = root.select(&found).map(element_text).collect();
    normalize(&parts.join(" "))
}

fn element_text(element: ElementRef) -> String {
    normalize(&element.text().collect::<String>())
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn visible_text(root: ElementRef) -> String {
    root.descendants()
        .filter_map(|node| match node.value() {
            Node::Text(text) if !inside_raw_text(node) => Some(text.to_string()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Text(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn inside_raw_text(node: NodeRef<'_, Node>) -> bool {
    node.parent()
        .and_then(|parent| parent.value().as_element())
        .is_some_and(|element| matches!(element.name(), "script" | "style"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_from_the_matching_bracket() {
        let x_data =
            "{ rows: [[1, \"12\", \"https://mangadar.com/x/\", 1700000000, 1]], other: [1] }";
        assert_eq!(
            rows_json(x_data),
            Some("[[1, \"12\", \"https://mangadar.com/x/\", 1700000000, 1]]")
        );
        assert_eq!(rows_json("{ other: [1] }"), None);
    }

    #[test]
    fn chapter_rows_skip_short_and_blank_entries() {
        let rows =
            r#"[[1, "12", "https://mangadar.com/x/", 1700000000, 1], [2, "13", "", 1, 1], [3]]"#;
        let chapters = parse_rows(rows).unwrap_or_default();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/x/");
        assert_eq!(chapters.first().unwrap().name, "الفصل 12");
        assert_eq!(chapters.first().unwrap().chapter_number, 12.0);
        assert_eq!(chapters.first().unwrap().date_upload, 1_700_000_000_000);
    }
}
