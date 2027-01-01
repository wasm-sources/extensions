use scraper::node::Node;
use scraper::{ElementRef, Html};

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

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    walk(element, &mut out);
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

pub(crate) fn fragment_text(fragment: &str) -> String {
    let doc = Html::parse_fragment(fragment);
    let body = scraper::Selector::parse("body").ok();
    match body.and_then(|selector| doc.select(&selector).next()) {
        Some(body) => jsoup_text(body),
        None => jsoup_text(doc.root_element()),
    }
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
    fn fragment_text_collapses_markup() {
        assert_eq!(
            fragment_text("【特典】<br>15歳のユナ。<br> <br> 生活！　PASH!"),
            "【特典】 15歳のユナ。 生活！　PASH!"
        );
    }

    #[test]
    fn fragment_text_keeps_ideographic_spaces() {
        assert_eq!(fragment_text("a　b"), "a　b");
        assert_eq!(fragment_text(" a\t b "), "a b");
        assert_eq!(fragment_text("<p>one</p><p>two</p>"), "one two");
    }
}
