use scraper::{ElementRef, Html, Node};

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "del",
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
    "hgroup",
    "hr",
    "html",
    "ins",
    "li",
    "listing",
    "main",
    "marquee",
    "menu",
    "nav",
    "ol",
    "p",
    "plaintext",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "template",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "xmp",
];

fn is_block(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

fn is_white(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{c}' | '\r' | '\u{1c}'..='\u{1f}')
}

pub(crate) fn html_text(value: &str) -> String {
    let document = Html::parse_document(value);
    let mut out = String::new();
    push_text(document.root_element(), &mut out);
    out.trim().to_owned()
}

fn push_text(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_normalized(out, &text.text),
            Node::Element(value) => {
                if !out.is_empty()
                    && (is_block(value.name()) || value.name() == "br")
                    && !out.ends_with(' ')
                {
                    out.push(' ');
                }
                if let Some(child_element) = ElementRef::wrap(child) {
                    push_text(child_element, out);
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

fn append_normalized(out: &mut String, text: &str) {
    let mut last_white = false;
    for ch in text.chars() {
        if is_white(ch) {
            if out.is_empty() || last_white {
                continue;
            }
            out.push(' ');
            last_white = true;
        } else {
            out.push(ch);
            last_white = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_entities_and_collapses_whitespace() {
        assert_eq!(
            html_text("To Love Ru &amp; Friends"),
            "To Love Ru & Friends"
        );
        assert_eq!(html_text("<p>a</p><p>b</p>"), "a b");
        assert_eq!(html_text("  a\n\n b  "), "a b");
    }
}
