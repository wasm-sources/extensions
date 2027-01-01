use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn strip_invisible(text: &str) -> String {
    text.chars()
        .filter(|character| !matches!(character, '\u{200B}' | '\u{AD}'))
        .collect()
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    strip_invisible(&raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    strip_invisible(&raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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

pub(crate) fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> Result<String, SourceError> {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map(String::from)
            .map_err(|error| SourceError::Other(error.to_string())),
        _ => Ok(String::new()),
    }
}

pub(crate) fn path_attr(base: &Url, el: ElementRef<'_>) -> Result<String, SourceError> {
    let absolute = abs_attr(base, el, "href")?;
    Url::parse(&absolute)
        .map(|url| url.path().to_owned())
        .map_err(|error| SourceError::Other(format!("invalid href {absolute}: {error}")))
}

pub(crate) fn full_size(url: &str) -> String {
    let bytes = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    let mut index = 0;
    while index < bytes.len() {
        if let Some(len) = bytes.get(index..).and_then(size_suffix_len) {
            index += len;
        } else {
            let next = url[index..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&url[index..index + next]);
            index += next;
        }
    }
    out
}

fn size_suffix_len(rest: &[u8]) -> Option<usize> {
    if rest.first() != Some(&b'-') {
        return None;
    }
    let width = rest
        .get(1..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if width == 0 || rest.get(1 + width) != Some(&b'x') {
        return None;
    }
    let height_start = 2 + width;
    let height = rest
        .get(height_start..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if height == 0 {
        return None;
    }
    let dot = height_start + height;
    if rest.get(dot) != Some(&b'.') {
        return None;
    }
    let extension = rest
        .get(dot + 1..)?
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
        .count();
    if extension == 0 {
        return None;
    }
    let end = dot + 1 + extension;
    match rest.get(end) {
        None | Some(&b'?') => Some(height_start + height),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_size_suffixes_are_removed() {
        assert_eq!(
            full_size("https://piescans.com/a/cover-300x450.jpg"),
            "https://piescans.com/a/cover.jpg"
        );
        assert_eq!(
            full_size("https://piescans.com/a/cover-300x450.jpg?v=1"),
            "https://piescans.com/a/cover.jpg?v=1"
        );
    }

    #[test]
    fn size_like_names_without_an_extension_stay() {
        assert_eq!(
            full_size("https://x.test/a-10x20/b"),
            "https://x.test/a-10x20/b"
        );
        assert_eq!(
            full_size("https://x.test/a-10x20.jpg/b"),
            "https://x.test/a-10x20.jpg/b"
        );
    }
}
