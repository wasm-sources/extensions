use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(element) if element.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text_or_null(el: ElementRef<'_>) -> Option<String> {
    let text = own_text(el);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn doc_base_url(_doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

pub(crate) fn strip_base(url: &str, base_url: &str) -> String {
    url.strip_prefix(base_url).unwrap_or(url).to_owned()
}

pub(crate) fn before_last(value: &str, delimiter: char) -> &str {
    value.rsplit_once(delimiter).map_or(value, |(head, _)| head)
}

pub(crate) fn after_last(value: &str, delimiter: char) -> &str {
    value.rsplit_once(delimiter).map_or(value, |(_, tail)| tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn before_last_keeps_the_whole_value_without_the_delimiter() {
        assert_eq!(before_last("/en/coser/132", '/'), "/en/coser");
        assert_eq!(before_last("132", '/'), "132");
        assert_eq!(after_last("/en/coser/132", '/'), "132");
    }
}
