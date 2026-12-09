use std::sync::LazyLock;

use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static BASE_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("base[href]").ok());

pub fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub fn select_first<'a>(
    document: &'a Html,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(document.select(&parse_selector(css)?).next())
}

pub fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            _ => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    let Some(value) = element.attr(attribute).map(str::trim) else {
        return String::new();
    };
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    if value.starts_with('/') {
        let origin = &base[..url::Position::BeforePath];
        return format!("{origin}{value}");
    }
    base.join(value).map_or_default(Into::into)
}

pub fn document_base(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Some(selector) = BASE_SELECTOR.as_ref()
        && let Some(element) = document.select(selector).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}
