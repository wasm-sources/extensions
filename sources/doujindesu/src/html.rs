use scraper::{ElementRef, Html, Node, Selector};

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

pub(crate) fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    Html::parse_fragment(text).root_element().text().collect()
}

pub(crate) fn inner_html(markup: &str, selector: &str) -> String {
    let fragment = Html::parse_fragment(markup);
    if let Ok(selector) = Selector::parse(selector)
        && let Some(element) = fragment.select(&selector).next()
    {
        return element.inner_html();
    }
    fragment.root_element().inner_html()
}

pub(crate) fn document_text(html: &str) -> String {
    let document = Html::parse_document(html);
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
    fn unescapes_one_entity_level() {
        assert_eq!(unescape_entities("&lt;p&gt;hi&lt;/p&gt;"), "<p>hi</p>");
        assert_eq!(unescape_entities("&amp;hellip;"), "&hellip;");
        assert_eq!(unescape_entities("no entities"), "no entities");
    }

    #[test]
    fn inner_html_returns_the_selected_element_content() {
        assert_eq!(
            inner_html(
                "<div class=\"rich-text-content\"><p>a</p></div><p>b</p>",
                ".rich-text-content"
            ),
            "<p>a</p>"
        );
    }

    #[test]
    fn document_text_separates_blocks_like_jsoup() {
        assert_eq!(document_text("<p>a</p><p>b</p>"), "a b");
        assert_eq!(document_text("<p>a<br>b</p>"), "a b");
        assert_eq!(document_text("<p>  a \n  b  </p>"), "a b");
    }
}
