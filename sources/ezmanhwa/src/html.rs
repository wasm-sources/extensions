use scraper::{ElementRef, Html, Node};

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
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
    "noscript",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tfoot",
    "tr",
    "ul",
];

fn is_block_tag(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

fn collect_text(el: ElementRef<'_>, out: &mut String) {
    let tag = el.value().name();
    if matches!(tag, "script" | "style") {
        return;
    }
    if is_block_tag(tag) && !out.ends_with(' ') {
        out.push(' ');
    }
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_text(child_el, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    if is_block_tag(tag) && !out.ends_with(' ') {
        out.push(' ');
    }
}

#[must_use]
pub(crate) fn jsoup_doc_text(html: &str) -> String {
    let doc = Html::parse_document(html);
    let mut raw = String::new();
    collect_text(doc.root_element(), &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_plain_and_html_descriptions() {
        assert_eq!(
            jsoup_doc_text("<p>First paragraph.</p><p>Second paragraph.</p>"),
            "First paragraph. Second paragraph."
        );
        assert_eq!(
            jsoup_doc_text("Line 1<br>Line 2 &amp; more"),
            "Line 1 Line 2 & more"
        );
        assert_eq!(
            jsoup_doc_text("  Plain   text\n\twith spaces  "),
            "Plain text with spaces"
        );
        assert_eq!(
            jsoup_doc_text("<script>ignored()</script><p>Visible</p>"),
            "Visible"
        );
    }
}
