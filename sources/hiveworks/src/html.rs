use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn select_all<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&selector(css)?).collect())
}

pub(crate) fn select_in<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(element.select(&selector(css)?).collect())
}

pub(crate) fn first_in<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(element.select(&selector(css)?).next())
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn joined_text(elements: &[ElementRef<'_>]) -> String {
    elements
        .iter()
        .map(|element| text(*element))
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn absolute(base: &Url, value: Option<&str>) -> String {
    let Some(raw) = value.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return String::new();
    };
    if raw.starts_with("https://") || raw.starts_with("http://") {
        raw.to_owned()
    } else if let Some(rest) = raw.strip_prefix("//").filter(|rest| !rest.starts_with('/')) {
        format!("{}://{rest}", base.scheme())
    } else if raw.starts_with('/') {
        format!("{}{raw}", base.origin().ascii_serialization())
    } else {
        base.join(raw).map_or_else(|_| String::new(), String::from)
    }
}

pub(crate) fn first_absolute_src(elements: &[ElementRef<'_>], base: &Url) -> String {
    elements
        .iter()
        .map(|element| absolute(base, element.value().attr("src")))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

pub(crate) fn first_attr(elements: &[ElementRef<'_>], name: &str) -> String {
    elements
        .iter()
        .find_map(|element| element.value().attr(name))
        .unwrap_or_default()
        .to_owned()
}
