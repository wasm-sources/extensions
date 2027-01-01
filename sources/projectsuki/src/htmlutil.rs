use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Selector {
    #[expect(clippy::expect_used, reason = "constant valid selector")]
    Selector::parse(css).expect("static selector")
}

pub(crate) fn display_none_regex() -> &'static Regex {
    static REGEX: LazyLock<Regex> = LazyLock::new(|| {
        #[expect(clippy::expect_used, reason = "constant valid display:none regex")]
        Regex::new(r"(?i)display: ?none;?").expect("static display:none regex")
    });
    &REGEX
}

pub(crate) fn jsoup_abs(base: &Url, value: &str) -> Option<Url> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return Url::parse(value).ok();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return Url::parse(&format!("{}://{rest}", base.scheme())).ok();
    }
    if value.starts_with('/') {
        let host = base.host_str()?;
        let port = base
            .port()
            .map_or_else(String::new, |port| format!(":{port}"));
        return Url::parse(&format!("{}://{host}{port}{value}", base.scheme())).ok();
    }
    base.join(value).ok()
}

pub(crate) fn attr_abs(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<Url> {
    element
        .attr(attribute)
        .and_then(|value| jsoup_abs(base, value))
}

fn append_normalized(out: &mut String, text: &str) {
    let mut in_space = out.is_empty();
    for character in text.chars() {
        if character.is_ascii_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(character);
            in_space = false;
        }
    }
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => append_normalized(&mut raw, &text.text),
            Node::Element(inner) if inner.name() == "br" || is_block(inner.name()) => {
                push_space(&mut raw);
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.trim().to_owned()
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(inner) if inner.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn whole_text(element: ElementRef<'_>) -> String {
    jsoup_text(element)
}

pub(crate) fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .value()
        .attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

pub(crate) fn attribute_contains_display_none(element: ElementRef<'_>) -> bool {
    element
        .attr("style")
        .is_some_and(|style| display_none_regex().is_match(style))
}
