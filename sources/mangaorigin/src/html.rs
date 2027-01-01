use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "li"
            | "table"
            | "caption"
            | "thead"
            | "tfoot"
            | "tbody"
            | "colgroup"
            | "col"
            | "tr"
            | "th"
            | "td"
            | "video"
            | "audio"
            | "canvas"
            | "details"
            | "menu"
            | "plaintext"
            | "template"
            | "article"
            | "main"
            | "svg"
            | "math"
            | "center"
    )
}

fn append_normalized_whitespace(accum: &mut String, raw: &str) {
    let mut last_was_whitespace = false;
    for ch in raw.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            last_was_whitespace = true;
            continue;
        }
        if last_was_whitespace {
            accum.push(' ');
            last_was_whitespace = false;
        }
        accum.push(ch);
    }
}

pub(crate) fn element_text(element: ElementRef<'_>) -> String {
    let mut accum = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => append_normalized_whitespace(&mut accum, text.text.as_ref()),
            Node::Element(inner) => {
                let name = inner.name();
                if (is_block_tag(name) || name == "br")
                    && !accum.is_empty()
                    && !accum.ends_with(char::is_whitespace)
                {
                    accum.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    accum.trim().to_owned()
}

pub(crate) fn abs_url(element: ElementRef<'_>, attr: &str, base: Option<&str>) -> String {
    let Some(raw) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return raw.to_owned();
    }
    base.and_then(|base| url::Url::parse(base).ok())
        .and_then(|base| base.join(raw).ok())
        .map_or_else(String::new, Into::into)
}
