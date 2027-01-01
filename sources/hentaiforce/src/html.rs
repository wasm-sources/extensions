use std::sync::LazyLock;

use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static NEXT_PAGE_RE: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse(".pagination a[rel=next]").ok());

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn next_page_selector() -> Result<Selector, SourceError> {
    NEXT_PAGE_RE
        .clone()
        .ok_or_else(|| SourceError::Other("invalid next page selector".to_owned()))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

pub(crate) fn contains_own_text(el: ElementRef<'_>, needle: &str) -> bool {
    own_text(el).to_lowercase().contains(&needle.to_lowercase())
}

pub(crate) fn attr_or_null(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = el.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    Some(base.join(value).map_or_else(|_| String::new(), Into::into))
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(element) = doc.select(&selector).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}
