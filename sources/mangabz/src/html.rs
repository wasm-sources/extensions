use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};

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

pub(crate) fn element_children(el: ElementRef<'_>) -> Vec<ElementRef<'_>> {
    el.children().filter_map(ElementRef::wrap).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn parse(html: &str) -> Html {
        Html::parse_fragment(html)
    }

    #[test]
    fn own_text_skips_child_elements_and_normalizes_space() {
        let doc = parse("<p>  第2卷  <span>（190P）</span> </p>");
        let sel = parse_selector("p").unwrap();
        let element = doc.select(&sel).next().unwrap();
        assert_eq!(own_text(element), "第2卷");
        let child = element_children(element);
        assert_eq!(child.len(), 1);
        assert_eq!(own_text(*child.first().unwrap()), "（190P）");
    }

    #[test]
    fn jsoup_text_collapses_whitespace_across_descendants() {
        let doc = parse("<h2 class=\"title\">\n  <a href=\"/73bz/\">鬼灭之刃</a>\n</h2>");
        let sel = parse_selector("h2").unwrap();
        let element = doc.select(&sel).next().unwrap();
        assert_eq!(jsoup_text(element), "鬼灭之刃");
    }

    #[test]
    fn own_text_turns_breaks_into_spaces() {
        let doc = parse("<p>a<br>b</p>");
        let sel = parse_selector("p").unwrap();
        let element = doc.select(&sel).next().unwrap();
        assert_eq!(own_text(element), "a b");
    }
}
