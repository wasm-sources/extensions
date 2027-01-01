use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn html_unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = input.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first<'a>(html: &'a Html, css: &str) -> Result<ElementRef<'a>, Box<dyn std::error::Error>> {
        let selector = Selector::parse(css).map_err(|error| format!("{error}"))?;
        html.select(&selector)
            .next()
            .ok_or_else(|| format!("no element matches {css}").into())
    }

    #[test]
    fn text_is_whitespace_normalized_like_jsoup() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document("<div class=\"x\">\n  Hello <b>World</b>\n  ! </div>");
        assert_eq!(jsoup_text(first(&html, ".x")?), "Hello World !");
        Ok(())
    }

    #[test]
    fn own_text_skips_child_elements() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document("<h1>My Title <span>Ongoing</span></h1>");
        assert_eq!(own_text(first(&html, "h1")?), "My Title");
        Ok(())
    }

    #[test]
    fn html_unescape_decodes_entities_and_preserves_angle_brackets() {
        assert_eq!(
            html_unescape("A &amp; B &#39;C&#39; &lt;tag&gt; <literal>"),
            "A & B 'C' <tag> <literal>"
        );
        assert_eq!(html_unescape("plain text"), "plain text");
    }
}
