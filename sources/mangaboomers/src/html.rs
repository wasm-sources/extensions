use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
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

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    let mut last_was_white = false;
    let mut reached_non_white = false;
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                let strip_leading = out.ends_with(char::is_whitespace);
                for ch in text.text.chars() {
                    if ch.is_whitespace() {
                        if (strip_leading && !reached_non_white) || last_was_white {
                            continue;
                        }
                        out.push(' ');
                        last_was_white = true;
                    } else {
                        out.push(ch);
                        last_was_white = false;
                        reached_non_white = true;
                    }
                }
            }
            Node::Element(element)
                if !out.is_empty()
                    && (BLOCK_TAGS.contains(&element.name()) || element.name() == "br")
                    && !out.ends_with(char::is_whitespace) =>
            {
                out.push(' ');
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    #[test]
    fn text_collapses_whitespace_like_jsoup() {
        let doc = Html::parse_document("<p>  a\n b  <b>c</b> </p><p>d</p>");
        let selector = Selector::parse("p").expect("selector");
        let texts: Vec<String> = doc.select(&selector).map(jsoup_text).collect();
        assert_eq!(texts, ["a b c", "d"]);
    }
}
