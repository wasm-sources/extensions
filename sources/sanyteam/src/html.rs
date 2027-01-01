use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn is_java_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

pub(crate) fn is_actually_whitespace(ch: char) -> bool {
    is_java_whitespace(ch) || ch == '\u{a0}'
}

fn is_invisible(ch: char) -> bool {
    matches!(ch, '\u{200b}' | '\u{feff}' | '\u{ad}')
}

pub(crate) fn normalise_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_white = false;
    for ch in raw.chars() {
        if is_actually_whitespace(ch) {
            if last_was_white {
                continue;
            }
            out.push(' ');
            last_was_white = true;
        } else if !is_invisible(ch) {
            out.push(ch);
            last_was_white = false;
        }
    }
    out
}

pub(crate) fn java_trim(text: &str) -> &str {
    text.trim_matches(is_java_whitespace)
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    java_trim(&normalise_whitespace(&el.text().collect::<String>())).to_owned()
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&normalise_whitespace(text.text.as_ref())),
            Node::Element(element) if element.name() == "br" && !raw.is_empty() => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    java_trim(&raw).to_owned()
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr) {
        None => String::new(),
        Some(value) => base.join(value).map_or_default(Into::into),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}
