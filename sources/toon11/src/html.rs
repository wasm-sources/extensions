use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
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
    "header",
    "hr",
    "li",
    "main",
    "nav",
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

const DATA_TAGS: &[&str] = &["script", "style"];

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn append_normalised(out: &mut String, text: &str) {
    let mut last_was_white = false;
    let mut reached_non_white = false;
    let strip_leading = out.ends_with(char::is_whitespace);
    for ch in text.chars() {
        if ch.is_whitespace() {
            if (strip_leading && !reached_non_white) || last_was_white {
                continue;
            }
            out.push(' ');
            last_was_white = true;
        } else {
            out.push(ch);
            last_was_white = false;
            reached_non_white = true;
        }
    }
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                if !node
                    .ancestors()
                    .any(|ancestor| matches!(ancestor.value(), Node::Element(e) if DATA_TAGS.contains(&e.name())))
                {
                    append_normalised(&mut out, &text.text);
                }
            }
            Node::Element(element)
                if !out.is_empty()
                    && (BLOCK_TAGS.contains(&element.name()) || element.name() == "br")
                    && !out.ends_with(char::is_whitespace) =>
            {
                out.push(' ');
            }
            Node::Document | Node::Fragment | Node::Doctype(_) | Node::Comment(_) | Node::Element(_) | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn raw_text(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect()
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

pub(crate) fn base_url_of(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

pub(crate) fn next_span_after_label(doc: &scraper::Html, label: &str) -> Option<String> {
    let span = parse_selector("span").ok()?;
    for candidate in doc.select(&span) {
        if !jsoup_text(candidate).contains(label) {
            continue;
        }
        if let Some(sibling) = candidate.next_siblings().find_map(ElementRef::wrap)
            && sibling.value().name() == "span"
        {
            return Some(jsoup_text(sibling));
        }
    }
    None
}
