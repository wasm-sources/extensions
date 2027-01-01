use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn fragment_text(html: &str) -> String {
    let doc = Html::parse_fragment(html);
    let mut raw = String::new();
    collect(&doc.root_element(), &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect(element: &ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(value) => {
                let block = is_block(value.name());
                if block {
                    out.push(' ');
                }
                if let Some(element) = ElementRef::wrap(child) {
                    collect(&element, out);
                }
                if block {
                    out.push(' ');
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

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "br"
            | "dd"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragment_text_inserts_space_between_blocks() {
        assert_eq!(
            fragment_text("<p>Hello <b>world</b></p><p>Again</p>"),
            "Hello world Again"
        );
        assert_eq!(fragment_text("<p>single</p>"), "single");
    }

    #[test]
    fn fragment_text_keeps_inline_text_together() {
        assert_eq!(fragment_text("<p>a<br>b</p>"), "a b");
    }
}
