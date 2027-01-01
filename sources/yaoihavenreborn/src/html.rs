use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn info(doc: &Html, label: &str) -> Option<String> {
    let rows = parse_selector("v-row").ok()?;
    let cols = parse_selector("v-col").ok()?;
    let row = doc
        .select(&rows)
        .find(|row| row.select(&cols).next().map(jsoup_text).as_deref() == Some(label))?;
    let value = row.select(&cols).nth(1).map(jsoup_text)?;
    if value.is_empty() { None } else { Some(value) }
}

pub(crate) fn page_images(doc: &Html, base: &Url) -> Vec<String> {
    let Ok(images) = parse_selector("v-img[src]") else {
        return Vec::new();
    };
    doc.select(&images)
        .filter(|image| {
            image
                .attr("src")
                .unwrap_or_default()
                .starts_with("/media/doujinshi/")
        })
        .map(|image| {
            base.join(image.attr("src").unwrap_or_default())
                .map_or_default(Into::into)
        })
        .collect()
}
