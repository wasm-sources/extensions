use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn normalize_text(text: &str) -> String {
    text.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw);
    normalize_text(&raw)
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize_text(&raw)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            if value.starts_with("http://") || value.starts_with("https://") {
                value.to_owned()
            } else {
                base.join(value).map_or_default(Into::into)
            }
        }
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "caption"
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
            | "hr"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tfoot"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => text.push_str(&node.text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    fn text(html: &str) -> String {
        let doc = Html::parse_fragment(html);
        jsoup_text(doc.root_element())
    }

    #[test]
    fn collapses_whitespace_and_joins_inline_elements() {
        assert_eq!(
            text("<span class=\"ch-name\">\n  Bölüm 49.5\t\t<span>Özel Bölüm</span>\n</span>"),
            "Bölüm 49.5 Özel Bölüm"
        );
    }

    #[test]
    fn splits_block_elements() {
        assert_eq!(text("<div>A</div><div>B</div>"), "A B");
    }

    #[test]
    fn keeps_the_path_and_query_without_the_domain() {
        assert_eq!(
            strip_domain("https://xiaoaitoon.org.tr/manga/sahne-arkasi/bolum-50/"),
            "/manga/sahne-arkasi/bolum-50/"
        );
        assert_eq!(strip_domain("/manga/x/"), "/manga/x/");
    }
}
