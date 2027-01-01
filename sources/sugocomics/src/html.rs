use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    normalise_whitespace(&element.text().collect::<String>())
}

pub(crate) fn text_or_none(element: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(element);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn first<'a>(parent: ElementRef<'a>, css: &str) -> Result<ElementRef<'a>, SourceError> {
    parent
        .select(&selector(css)?)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing element {css}")))
}

fn normalise_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_invisible(ch) {
            continue;
        }
        if is_whitespace(ch) {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn is_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{a0}')
}

fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{feff}'
    )
}

#[must_use]
pub(crate) fn has_next_page(doc: &Html) -> bool {
    selector("ul.result-pager li.active + li")
        .is_ok_and(|selector| doc.select(&selector).next().is_some())
}
