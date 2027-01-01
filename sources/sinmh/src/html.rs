use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn css(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

pub(crate) fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_attr(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

pub(crate) fn path_and_query(absolute: &str) -> String {
    Url::parse(absolute).map_or_else(
        |_| String::new(),
        |url| match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        },
    )
}
