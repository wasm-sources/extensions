use ext_common::api::SourceError;
use scraper::node::Node;
use scraper::{ElementRef, Html, Selector};
use url::Url;

const BLOCKS: &[&str] = &[
    "html",
    "head",
    "body",
    "frameset",
    "script",
    "noscript",
    "style",
    "title",
    "frame",
    "noframes",
    "section",
    "nav",
    "aside",
    "hgroup",
    "header",
    "footer",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "pre",
    "div",
    "blockquote",
    "hr",
    "address",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "ins",
    "del",
    "dl",
    "dt",
    "dd",
    "li",
    "table",
    "caption",
    "th",
    "td",
    "article",
    "main",
    "details",
    "summary",
    "iframe",
    "canvas",
    "br",
];

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    walk(element, &mut out);
    while out.ends_with(' ') {
        out.pop();
    }
    out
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

#[must_use]
pub(crate) fn has_next_page(doc: &Html) -> bool {
    selector(".pagination-list-item.to-next:not(.disabled)")
        .is_ok_and(|selector| doc.select(&selector).next().is_some())
}

fn walk(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => push_text(out, &text.text),
            Node::Element(value) => {
                let block = BLOCKS.contains(&value.name());
                if block {
                    push_space(out);
                }
                if let Some(child) = ElementRef::wrap(child) {
                    walk(child, out);
                }
                if block {
                    push_space(out);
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

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

fn push_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        if matches!(
            ch,
            '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'
                ..='\u{202e}' | '\u{2060}' | '\u{feff}'
        ) {
            continue;
        }
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{a0}') {
            push_space(out);
        } else {
            out.push(ch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsoup_text_collapses_whitespace_and_blocks() {
        let doc = Html::parse_fragment("<div> a\n b </div><p>c</p>");
        assert_eq!(jsoup_text(doc.root_element()), "a b c");
    }

    #[test]
    fn abs_url_resolves_relative_sources() {
        let base = Url::parse("https://manga-5.com/ranking").unwrap();
        let doc = Html::parse_fragment("<img data-src=\"/contents/a.jpg\">");
        let images = Selector::parse("img").unwrap();
        let image = doc.select(&images).next().unwrap();
        assert_eq!(
            abs_url(&base, image, "data-src"),
            "https://manga-5.com/contents/a.jpg"
        );
        assert_eq!(abs_url(&base, image, "src"), "");
    }
}
