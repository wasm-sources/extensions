use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) const COVER_FALLBACK_PREFIX: &str = "fallback-url:";

static THUMBNAIL_SIZE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-[0-9]+x[0-9]+(\.[a-zA-Z]+)$").ok());

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn text_or_none(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            if value.starts_with("http://") || value.starts_with("https://") {
                value.to_owned()
            } else {
                base.join(value).map_or_default(Into::into)
            }
        }
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

pub(crate) fn plain_image_url(el: ElementRef<'_>, base: &Url) -> Option<String> {
    for attr in ["data-lazy-src", "data-src", "src"] {
        let url = abs_url(base, el, attr);
        if !url.is_empty() {
            return (!url.starts_with("data:")).then_some(url);
        }
    }
    None
}

pub(crate) fn cover_url(el: ElementRef<'_>, base: &Url) -> Option<String> {
    plain_image_url(el, base).map(|url| to_cover_url(&url))
}

pub(crate) fn to_cover_url(raw: &str) -> String {
    let Some(re) = THUMBNAIL_SIZE_RE.as_ref() else {
        return raw.to_owned();
    };
    let original = re.replace(raw, "$1");
    if original == raw {
        return raw.to_owned();
    }
    let Ok(mut parsed) = Url::parse(original.as_ref()) else {
        return raw.to_owned();
    };
    parsed.set_fragment(None);
    format!("{parsed}#{COVER_FALLBACK_PREFIX}{raw}")
}

pub(crate) fn fallback_cover_urls(url: &str) -> Vec<String> {
    let Ok(parsed) = Url::parse(url) else {
        return Vec::new();
    };
    let Some(thumbnail) = parsed
        .fragment()
        .and_then(|frag| frag.strip_prefix(COVER_FALLBACK_PREFIX))
    else {
        return Vec::new();
    };
    let medium = THUMBNAIL_SIZE_RE.as_ref().map_or_else(
        || thumbnail.to_owned(),
        |re| re.replace(thumbnail, "-720x970$1").into_owned(),
    );
    let mut out = vec![medium];
    if out.first().is_some_and(|first| first != thumbnail) {
        out.push(thumbnail.to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_cover_url_strips_thumbnail_size_and_attaches_fallback() {
        assert_eq!(
            to_cover_url("https://soaicacomic2.top/wp-content/uploads/2021/11/a.jpg-150x150.jpg"),
            "https://soaicacomic2.top/wp-content/uploads/2021/11/a.jpg.jpg#fallback-url:https://soaicacomic2.top/wp-content/uploads/2021/11/a.jpg-150x150.jpg"
        );
        assert_eq!(
            to_cover_url("https://soaicacomic2.top/wp-content/uploads/2021/11/a.webp"),
            "https://soaicacomic2.top/wp-content/uploads/2021/11/a.webp"
        );
    }

    #[test]
    fn fallback_cover_urls_builds_medium_then_thumbnail() {
        let with_fallback = to_cover_url("https://example.com/uploads/cover-150x150.webp");
        assert_eq!(
            fallback_cover_urls(&with_fallback),
            vec![
                "https://example.com/uploads/cover-720x970.webp".to_owned(),
                "https://example.com/uploads/cover-150x150.webp".to_owned(),
            ]
        );
        let already_medium = to_cover_url("https://example.com/uploads/cover-720x970.webp");
        assert_eq!(
            fallback_cover_urls(&already_medium),
            vec!["https://example.com/uploads/cover-720x970.webp".to_owned()]
        );
    }
}
