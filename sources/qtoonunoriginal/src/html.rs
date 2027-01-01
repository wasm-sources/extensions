use std::fmt::Write as _;

use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

const QUERY_UNRESERVED: &str = "-._~!$'()*,;:@/?";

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

#[must_use]
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || QUERY_UNRESERVED.contains(character) {
            out.push(character);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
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

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                if !node.ancestors().any(|ancestor| {
                    matches!(ancestor.value(), Node::Element(e) if DATA_TAGS.contains(&e.name()))
                }) {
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

#[must_use]
pub(crate) fn direct_text_nodes(el: ElementRef<'_>) -> Vec<String> {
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
        .map(|raw| {
            let mut out = String::new();
            append_normalised(&mut out, raw);
            out.trim().to_owned()
        })
        .collect()
}

#[must_use]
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

#[must_use]
pub(crate) fn text_of(el: Option<ElementRef<'_>>) -> Option<String> {
    el.map(jsoup_text)
}

#[must_use]
pub(crate) fn attr_of(el: Option<ElementRef<'_>>, attr: &str) -> Option<String> {
    el.and_then(|el| el.attr(attr))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    #[test]
    fn text_collapses_whitespace_and_breaks_on_blocks() {
        let doc = Html::parse_fragment("<div><p>one <b>two</b></p><p>three<br>four</p></div>");
        let p = doc
            .root_element()
            .select(&parse_selector("div").unwrap())
            .next()
            .unwrap();
        assert_eq!(jsoup_text(p), "one two three four");
    }

    #[test]
    fn direct_text_nodes_ignore_nested_ones() {
        let doc = Html::parse_fragment(
            "<div id='a'><span>label:</span> value <span>12</span> tail </div>",
        );
        let el = doc
            .root_element()
            .select(&parse_selector("#a").unwrap())
            .next()
            .unwrap();
        assert_eq!(
            direct_text_nodes(el),
            vec!["value".to_owned(), "tail".to_owned()]
        );
    }

    #[test]
    fn abs_url_resolves_relative_and_keeps_absolute() {
        let doc =
            Html::parse_fragment("<a href='/manhwa/1/x'>x</a><a href='https://cdn/a.jpg'>y</a>");
        let selector = parse_selector("a").unwrap();
        let mut links = doc.root_element().select(&selector);
        let base = Url::parse("https://qtoon.org/browse?page=2").unwrap();
        assert_eq!(
            abs_url(&base, links.next().unwrap(), "href"),
            "https://qtoon.org/manhwa/1/x"
        );
        assert_eq!(
            abs_url(&base, links.next().unwrap(), "href"),
            "https://cdn/a.jpg"
        );
    }
}
