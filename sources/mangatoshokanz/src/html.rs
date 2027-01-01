use scraper::{ElementRef, Html, Node, Selector};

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
                if BLOCK_TAGS.contains(&node_element.name()) {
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

pub(crate) fn selector(css: &str) -> Option<Selector> {
    Selector::parse(css).ok()
}

pub(crate) fn first_text(root: &Html, css: &str) -> Option<String> {
    let sel = selector(css)?;
    root.select(&sel).next().map(text)
}

pub(crate) fn child_text(el: ElementRef<'_>, css: &str) -> Option<String> {
    let sel = selector(css)?;
    el.select(&sel).next().map(text)
}
