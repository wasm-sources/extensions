use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in el.descendants() {
        match node.value() {
            scraper::Node::Text(text) => raw.push_str(text),
            scraper::Node::Element(element)
                if matches!(
                    element.name(),
                    "p" | "br" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr"
                ) =>
            {
                raw.push(' ');
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(", ")
}

pub(crate) fn text_or_null(el: Option<ElementRef<'_>>) -> Option<String> {
    el.map(jsoup_text).filter(|text| !text.is_empty())
}

pub(crate) fn attr_or_null(el: ElementRef<'_>, name: &str) -> Option<String> {
    el.attr(name)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

pub(crate) fn last_segment(url: &str) -> Result<String, SourceError> {
    parse_url(url)?
        .path_segments()
        .and_then(|mut segments| {
            segments
                .rfind(|segment| !segment.is_empty())
                .map(str::to_owned)
        })
        .ok_or_else(|| SourceError::Other(format!("no path segment in {url}")))
}

pub(crate) fn parse_local_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d/%m/%y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).single())
        .map_or(0, |date_time| date_time.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_local_midnight() {
        let expected = Local
            .with_ymd_and_hms(2026, 6, 9, 0, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_local_date("09/06/26"), expected);
        assert_eq!(parse_local_date(" 32/01/26 "), 0);
        assert_eq!(parse_local_date(""), 0);
    }

    #[test]
    fn the_last_segment_skips_trailing_slashes() {
        assert_eq!(
            last_segment("https://toonlook.com/manhwa/h-mate-friends-with-benefits/").unwrap(),
            "h-mate-friends-with-benefits"
        );
        assert_eq!(
            last_segment("https://toonlook.com/manhwa/h-mate/29-chapter-101/").unwrap(),
            "29-chapter-101"
        );
    }
}
