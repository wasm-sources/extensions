use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub fn base_url(base: &str) -> Result<Url, SourceError> {
    Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))
}

pub fn absolute(base: &Url, value: &str) -> Option<String> {
    base.join(value).ok().map(String::from)
}

pub fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn jsoup_text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

pub fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.to_string()),
            _ => None,
        })
        .collect();
    normalize(&raw)
}

pub fn first_text(element: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    Ok(element.select(&selector(css)?).next().map(jsoup_text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_whitespace() {
        assert_eq!(normalize("  Capítulo \n 36  "), "Capítulo 36");
    }
}
