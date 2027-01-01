use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static PLACEHOLDER_ID: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<template\b[^>]*\bid="P:([^"]+)""#).ok());

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    collapse(&raw)
}

pub(crate) fn collapse(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(el) if el.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    collapse(&raw)
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn merge_streamed_chunks(html: &str) -> String {
    let mut document = html.to_owned();
    if !document.contains("id=\"S:") {
        return document;
    }
    for _ in 0..128 {
        let chunks = find_chunks(&document);
        let mut applied = None;
        for chunk in &chunks {
            if let Some((start, end)) = find_placeholder(&document, &chunk.id) {
                applied = Some((chunk.clone(), start, end));
                break;
            }
        }
        let Some((chunk, placeholder_start, placeholder_end)) = applied else {
            break;
        };
        let inner = document[chunk.inner_start..chunk.inner_end].to_owned();
        document = splice(
            &document,
            &chunk,
            placeholder_start,
            placeholder_end,
            &inner,
        );
    }
    document
}

fn splice(html: &str, chunk: &Chunk, start: usize, end: usize, inner: &str) -> String {
    let mut out = String::with_capacity(html.len());
    if chunk.end <= start {
        out.push_str(&html[..chunk.start]);
        out.push_str(&html[chunk.end..start]);
        out.push_str(inner);
        out.push_str(&html[end..]);
    } else {
        out.push_str(&html[..start]);
        out.push_str(inner);
        out.push_str(&html[end..chunk.start]);
        out.push_str(&html[chunk.end..]);
    }
    out
}

#[derive(Clone)]
struct Chunk {
    id: String,
    start: usize,
    inner_start: usize,
    inner_end: usize,
    end: usize,
}

enum Kind {
    Start,
    End,
    Other,
}

struct Tag {
    kind: Kind,
    name: String,
    start: usize,
    end: usize,
}

fn find_placeholder(html: &str, id: &str) -> Option<(usize, usize)> {
    let regex = PLACEHOLDER_ID.as_ref()?;
    for captures in regex.captures_iter(html) {
        if captures.get(1).map(|found| found.as_str()) != Some(id) {
            continue;
        }
        let whole = captures.get(0)?;
        let tag_start = whole.start();
        let gt = html[tag_start..].find('>')? + tag_start + 1;
        let close = html[gt..].find("</template>")? + gt;
        return Some((tag_start, close + "</template>".len()));
    }
    None
}

fn find_chunks(html: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut stack: Vec<(usize, bool, String, usize)> = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = html[cursor..].find('<') {
        let at = cursor + offset;
        let Some(tag) = tag_at(html, at) else {
            cursor = at + 1;
            continue;
        };
        match tag.kind {
            Kind::Start => {
                cursor = tag.end;
                if tag.name == "script" || tag.name == "style" {
                    let marker = format!("</{}", tag.name);
                    match find_ignore_case(html, tag.end, &marker) {
                        Some(found) => cursor = found,
                        None => break,
                    }
                    continue;
                }
                if tag.name != "div" {
                    continue;
                }
                let text = &html[tag.start..tag.end];
                let id = attr_value(text, "id").unwrap_or_default();
                let is_chunk = has_attr(text, "hidden") && id.starts_with("S:");
                stack.push((
                    tag.start,
                    is_chunk,
                    id.trim_start_matches("S:").to_owned(),
                    tag.end,
                ));
            }
            Kind::End => {
                cursor = tag.end;
                if tag.name != "div" {
                    continue;
                }
                if let Some((start, is_chunk, id, inner_start)) = stack.pop()
                    && is_chunk
                {
                    chunks.push(Chunk {
                        id,
                        start,
                        inner_start,
                        inner_end: tag.start,
                        end: tag.end,
                    });
                }
            }
            Kind::Other => cursor = tag.end,
        }
    }
    chunks
}

fn find_ignore_case(html: &str, from: usize, needle: &str) -> Option<usize> {
    let haystack = html.as_bytes();
    let needle = needle.as_bytes();
    (from..haystack.len()).find(|&start| {
        haystack
            .get(start..)
            .and_then(|rest| rest.get(..needle.len()))
            .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
    })
}

fn tag_at(html: &str, at: usize) -> Option<Tag> {
    let bytes = html.as_bytes();
    if html[at..].starts_with("<!--") {
        let close = html[at + 4..].find("-->")? + at + 4 + 3;
        return Some(Tag {
            kind: Kind::Other,
            name: String::new(),
            start: at,
            end: close,
        });
    }
    let end_tag = *bytes.get(at + 1)? == b'/';
    let name_start = at + if end_tag { 2 } else { 1 };
    let mut cursor = name_start;
    while cursor < bytes.len()
        && (bytes.get(cursor)?.is_ascii_alphanumeric()
            || matches!(*bytes.get(cursor)?, b'-' | b':' | b'_'))
    {
        cursor += 1;
    }
    if cursor == name_start {
        return Some(Tag {
            kind: Kind::Other,
            name: String::new(),
            start: at,
            end: (at + 1).min(bytes.len()),
        });
    }
    let name = html[name_start..cursor].to_ascii_lowercase();
    let mut quote = None;
    while cursor < bytes.len() {
        let byte = *bytes.get(cursor)?;
        match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => break,
                _ => {}
            },
        }
        cursor += 1;
    }
    Some(Tag {
        kind: if end_tag { Kind::End } else { Kind::Start },
        name,
        start: at,
        end: (cursor + 1).min(bytes.len()),
    })
}

fn has_attr(tag_text: &str, name: &str) -> bool {
    tag_text[1..]
        .split(|ch: char| ch.is_whitespace() || ch == '>' || ch == '/')
        .any(|token| token == name || token.starts_with(&format!("{name}=")))
}

fn attr_value<'a>(tag_text: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=");
    let mut from = 0;
    while let Some(offset) = tag_text[from..].find(&needle) {
        let at = from + offset;
        let boundary = at == 0
            || !tag_text
                .as_bytes()
                .get(at - 1)
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'-');
        if boundary {
            let rest = &tag_text[at + needle.len()..];
            if let Some(quoted) = rest.strip_prefix('"') {
                return quoted.find('"').map(|end| &quoted[..end]);
            }
            if let Some(quoted) = rest.strip_prefix('\'') {
                return quoted.find('\'').map(|end| &quoted[..end]);
            }
            let end = rest
                .find(|ch: char| ch.is_whitespace() || ch == '>')
                .unwrap_or(rest.len());
            return Some(&rest[..end]);
        }
        from = at + needle.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_chunk_content_into_its_placeholder() {
        let html = concat!(
            "<body><div hidden id=\"S:2\"><template id=\"P:3\"></template></div>",
            "<div hidden id=\"S:3\"><h1>Title</h1></div>",
            "<ol><template id=\"P:4\"></template></ol>",
            "<div hidden id=\"S:4\"><li>row</li></div></body>"
        );
        let merged = merge_streamed_chunks(html);
        assert!(merged.contains("<h1>Title</h1>"));
        assert!(merged.contains("<ol><li>row</li></ol>"));
        assert!(!merged.contains("id=\"S:3\""));
        assert!(!merged.contains("id=\"P:4\""));
    }

    #[test]
    fn keeps_chunks_without_a_placeholder() {
        let html = "<body><div hidden id=\"S:9\"><p>text</p></div></body>";
        assert_eq!(merge_streamed_chunks(html), html);
    }

    #[test]
    fn reads_attributes_and_own_text() {
        let tag = "<div hidden id=\"S:a\" class=\"x\">";
        assert_eq!(attr_value(tag, "id"), Some("S:a"));
        assert_eq!(attr_value(tag, "hidden"), None);
        assert!(has_attr(tag, "hidden"));
    }
}
