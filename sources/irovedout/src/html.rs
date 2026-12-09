use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};

pub fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub fn jsoup_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn last_text<'a>(els: impl Iterator<Item = ElementRef<'a>>) -> Option<String> {
    els.last().map(jsoup_text)
}
