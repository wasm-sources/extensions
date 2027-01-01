use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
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

pub(crate) fn body_base(body: &str, response_url: &str) -> Result<Url, SourceError> {
    let doc = Html::parse_document(body);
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

pub(crate) fn request_url(raw: &str) -> String {
    Url::parse(raw).map_or_else(|_| raw.to_owned(), String::from)
}
