use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn select_all<'a>(
    scope: ElementRef<'a>,
    css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(scope.select(&selector).collect())
}

pub(crate) fn select_first<'a>(
    scope: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(select_all(scope, css)?.into_iter().next())
}

pub(crate) fn texts(scope: ElementRef<'_>, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(select_all(scope, css)?
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect())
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

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    let base_href = select_first(doc.root_element(), "base[href]")?
        .and_then(|base| base.value().attr("href"))
        .map(str::trim)
        .filter(|href| !href.is_empty());
    Ok(base_href
        .and_then(|href| parsed.join(href).ok())
        .unwrap_or(parsed))
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.value().attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}
