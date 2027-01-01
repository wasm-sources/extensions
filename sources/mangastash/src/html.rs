use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "center",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(element) => {
                if BLOCK_TAGS.contains(&element.name())
                    && out.chars().next_back().is_some_and(|c| !c.is_whitespace())
                {
                    out.push(' ');
                }
                if let Some(element) = ElementRef::wrap(child) {
                    append_text(element, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn text_or_none(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve(base, value),
        _ => String::new(),
    }
}

pub(crate) fn resolve(base: &Url, value: &str) -> String {
    if value.contains("://") {
        value.to_owned()
    } else {
        base.join(value).map_or_default(Into::into)
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return raw_url.to_owned();
    };
    match rest.find('/') {
        Some(index) => percent_decode(&rest[index..]),
        None => String::new(),
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
            && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit)
            && let Ok(byte) = u8::from_str_radix(&raw[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const QUERY_SAFE: &[u8] = b"-._~*";

pub(crate) fn encode_query(raw: &str) -> String {
    encode(raw, QUERY_SAFE)
}
pub(crate) fn encode_path_segment(raw: &str) -> String {
    encode(raw, b"-._~*")
}

fn encode(raw: &str, safe: &[u8]) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    for (index, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii_alphanumeric() || safe.contains(&byte) {
            out.push(char::from(byte));
        } else if byte == b'%' && bytes.get(index + 1..).is_some_and(is_escape) {
            out.push('%');
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

fn is_escape(rest: &[u8]) -> bool {
    matches!(rest, [hi, lo, ..] if hi.is_ascii_hexdigit() && lo.is_ascii_hexdigit())
}
#[must_use]
pub(crate) fn first_segment(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return raw_url
            .trim_start_matches('/')
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
    };
    let path = match rest.find('/') {
        Some(index) => &rest[index + 1..],
        None => return String::new(),
    };
    path.split(['/', '?', '#'])
        .find(|segment| !segment.is_empty())
        .unwrap_or_default()
        .to_owned()
}
#[must_use]
pub(crate) fn cover_url(raw_url: &str) -> String {
    let Some((scheme, rest)) = raw_url.split_once("://") else {
        return raw_url.to_owned();
    };
    let Some(index) = rest.find('/') else {
        return raw_url.to_owned();
    };
    let (authority, path) = rest.split_at(index);
    let mut segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let Some(position) = segments.iter().position(|segment| *segment == "thumbnails") else {
        return raw_url.to_owned();
    };
    segments.remove(position);
    format!("{scheme}://{authority}/{}", segments.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_slug_from_a_href() {
        assert_eq!(
            first_segment("https://mangastash.org/romelia-senki/"),
            "romelia-senki"
        );
        assert_eq!(first_segment("/romelia-senki/"), "romelia-senki");
    }

    #[test]
    fn lifts_the_cover_out_of_the_thumbnails_folder() {
        assert_eq!(
            cover_url("https://mangastash.org/content/covers/thumbnails/romelia-senki.jpg"),
            "https://mangastash.org/content/covers/romelia-senki.jpg"
        );
        assert_eq!(
            cover_url("https://mangastash.org/content/covers/x.jpg"),
            "https://mangastash.org/content/covers/x.jpg"
        );
    }

    #[test]
    fn encodes_slashes_inside_path_segments() {
        assert_eq!(encode_path_segment("romelia-senki"), "romelia-senki");
        assert_eq!(encode_path_segment("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(encode_query("popular-month"), "popular-month");
        assert_eq!(encode_query("a&b"), "a%26b");
    }
}
