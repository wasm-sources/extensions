use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "br",
    "caption",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "li",
    "main",
    "nav",
    "noscript",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\u{c}' | '\r' | '\u{a0}')
}

fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if is_whitespace(character) {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(character);
    }
    out
}

fn collect(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(node_text) => out.push_str(node_text.text.as_ref()),
            Node::Element(node_element) => {
                let is_break = BLOCK_TAGS.contains(&node_element.name());
                if is_break {
                    out.push(' ');
                }
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect(child_el, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    collect(el, &mut raw);
    normalize(&raw)
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(node_text) => raw.push_str(node_text.text.as_ref()),
            Node::Element(node_element) if node_element.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    normalize(&raw)
}

pub(crate) fn base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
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
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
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
