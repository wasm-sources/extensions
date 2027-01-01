use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let base = Url::parse(response_url).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(doc
        .select(&parse_selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| base.join(href).ok())
        .unwrap_or(base))
}

pub(crate) fn abs_url(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_default(Into::into)
}

pub(crate) fn strip_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
        |url| url[url::Position::BeforePath..].to_owned(),
    )
}

pub(crate) fn normalized_text(text: &str) -> String {
    let mut normalized = String::new();
    for ch in text.chars() {
        match ch {
            '\u{200b}' | '\u{00ad}' => {}
            ' ' | '\t' | '\n' | '\r' | '\x0c' | '\u{a0}' => {
                if !normalized.ends_with(' ') {
                    normalized.push(' ');
                }
            }
            _ => normalized.push(ch),
        }
    }
    normalized
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut text = String::new();
    for edge in element.traverse() {
        match edge {
            ego_tree::iter::Edge::Open(node) => match node.value() {
                Node::Text(raw) => text.push_str(raw),
                Node::Element(tag) if is_block(tag.name()) || tag.name() == "br" => text.push(' '),
                Node::Document
                | Node::Fragment
                | Node::Doctype(_)
                | Node::Comment(_)
                | Node::Element(_)
                | Node::ProcessingInstruction(_) => {}
            },
            ego_tree::iter::Edge::Close(node) => {
                if node
                    .value()
                    .as_element()
                    .is_some_and(|tag| is_block(tag.name()))
                {
                    text.push(' ');
                }
            }
        }
    }
    normalized_text(&text).trim().to_owned()
}

pub(crate) fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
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
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}
