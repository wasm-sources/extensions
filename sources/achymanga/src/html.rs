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

pub(crate) fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&selector(css)?).next())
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

pub(crate) fn raw_text(element: ElementRef<'_>) -> String {
    element.text().collect()
}

pub(crate) fn attr_or_null(element: ElementRef<'_>, name: &str) -> Option<String> {
    element
        .value()
        .attr(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn absolute(base: &Url, value: Option<&str>) -> String {
    value
        .and_then(|raw| base.join(raw).ok())
        .map_or_default(String::from)
}

pub(crate) fn strip_domain(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let mut out = url.path().to_owned();
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    out
}
