use std::fmt::Write as _;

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

const QUERY_UNRESERVED: &str = "-._~!$'()*,;:@/?";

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
pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    let mut out = String::new();
    append_normalised(&mut out, &raw);
    out.trim().to_owned()
}

#[must_use]
pub(crate) fn whole_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_raw(&mut out, el);
    out
}

fn append_raw(out: &mut String, el: ElementRef<'_>) {
    for node in el.children() {
        match node.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => out.push('\n'),
            Node::Element(_) => {
                if let Some(child) = ElementRef::wrap(node) {
                    append_raw(out, child);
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

    fn element<'a>(doc: &'a Html, css: &str) -> ElementRef<'a> {
        let selector = parse_selector(css).unwrap();
        doc.root_element().select(&selector).next().unwrap()
    }

    #[test]
    fn text_collapses_whitespace_and_breaks_on_blocks() {
        let doc = Html::parse_fragment("<div><p>one <b>two</b></p><p>three<br>four</p></div>");
        assert_eq!(jsoup_text(element(&doc, "div")), "one two three four");
    }

    #[test]
    fn own_text_skips_child_elements() {
        let doc = Html::parse_fragment(
            "<div id='a'><span>label</span>  7379  title <span>12</span></div>",
        );
        assert_eq!(own_text(element(&doc, "#a")), "7379 title");
        assert_eq!(jsoup_text(element(&doc, "#a")), "label 7379 title 12");
    }

    #[test]
    fn whole_text_keeps_every_break_and_space() {
        let doc = Html::parse_fragment("<p id='a'>Line one<br />\nLine two <b>bold</b></p>");
        assert_eq!(whole_text(element(&doc, "#a")), "Line one\n\nLine two bold");
    }

    #[test]
    fn abs_url_resolves_relative_and_keeps_absolute() {
        let doc =
            Html::parse_fragment("<a href='/manga/1/x'>x</a><a href='https://cdn/a.jpg'>y</a>");
        let selector = parse_selector("a").unwrap();
        let mut links = doc.root_element().select(&selector);
        let base = Url::parse("https://mangalotus.com/page/2/?s=love").unwrap();
        assert_eq!(
            abs_url(&base, links.next().unwrap(), "href"),
            "https://mangalotus.com/manga/1/x"
        );
        assert_eq!(
            abs_url(&base, links.next().unwrap(), "href"),
            "https://cdn/a.jpg"
        );
    }

    #[test]
    fn query_components_encode_reserved_characters() {
        assert_eq!(encode_component("love"), "love");
        assert_eq!(encode_component("a b"), "a%20b");
        assert_eq!(encode_component("a&b=c"), "a%26b%3Dc");
    }
}
