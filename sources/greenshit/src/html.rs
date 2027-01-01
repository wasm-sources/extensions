use scraper::{ElementRef, Html, Node};

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "br"
            | "dd"
            | "details"
            | "dialog"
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
            | "hgroup"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "tr"
            | "ul"
    )
}

fn push_normalized(out: &mut String, text: &str, last_was_space: &mut bool) {
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000C}' | '\u{00A0}') {
            if !*last_was_space && !out.is_empty() {
                out.push(' ');
                *last_was_space = true;
            }
        } else if !matches!(ch, '\u{200B}' | '\u{00AD}') {
            out.push(ch);
            *last_was_space = false;
        }
    }
}

fn walk_element(el: ElementRef<'_>, out: &mut String, last_was_space: &mut bool) {
    let block = is_block_tag(el.value().name());
    if block && !*last_was_space && !out.is_empty() {
        out.push(' ');
        *last_was_space = true;
    }
    for child in el.children() {
        match child.value() {
            Node::Text(text) => push_normalized(out, &text.text, last_was_space),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    walk_element(child_el, out, last_was_space);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    if block && !*last_was_space && !out.is_empty() {
        out.push(' ');
        *last_was_space = true;
    }
}

#[must_use]
pub(crate) fn jsoup_fragment_text(html: &str) -> String {
    let fragment = Html::parse_fragment(html);
    let mut out = String::new();
    let mut last_was_space = false;
    walk_element(fragment.root_element(), &mut out, &mut last_was_space);
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_html_fragments_like_jsoup() {
        assert_eq!(
            jsoup_fragment_text("<p>Hello</p><p>World</p>"),
            "Hello World"
        );
        assert_eq!(jsoup_fragment_text("Line 1<br>Line 2"), "Line 1 Line 2");
        assert_eq!(jsoup_fragment_text("  A &amp; B \n\t C  "), "A & B C");
        assert_eq!(
            jsoup_fragment_text("a\u{00A0}b \u{200B}\u{200B}c\u{00AD}d"),
            "a b cd"
        );
        assert_eq!(jsoup_fragment_text(""), "");
    }
}
