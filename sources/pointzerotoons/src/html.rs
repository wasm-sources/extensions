use ext_common::api::SourceError;
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use url::{Position, Url};

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css:?}: {error:?}")))
}

pub(crate) fn select_first<'a>(
    root: &'a Html,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(root.select(&parse_selector(css)?).next())
}

pub(crate) fn select_first_in<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(element.select(&parse_selector(css)?).next())
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    normalize_text(&raw)
}

pub(crate) fn text_or_null(element: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(element);
    if text.is_empty() { None } else { Some(text) }
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

pub(crate) fn without_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    percent_decode_str(&parsed[Position::BeforePath..])
        .decode_utf8_lossy()
        .into_owned()
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn is_invisible(ch: char) -> bool {
    matches!(ch, '\u{ad}' | '\u{200b}' | '\u{feff}')
}

fn normalize_text(text: &str) -> String {
    let visible: String = text.chars().filter(|ch| !is_invisible(*ch)).collect();
    visible
        .split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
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
    use super::*;

    #[test]
    fn jsoup_text_joins_blocks_with_spaces() {
        let doc = Html::parse_fragment("<div><p>Uno.</p><p>Dos.</p><p></p></div>");
        let div = doc
            .root_element()
            .select(&parse_selector("div").unwrap())
            .next()
            .unwrap();
        assert_eq!(jsoup_text(div), "Uno. Dos.");
    }

    #[test]
    fn without_domain_keeps_the_path_and_the_query() {
        assert_eq!(
            without_domain("https://kitsuneyako.com/manga/black-clover/"),
            "/manga/black-clover/"
        );
        assert_eq!(
            without_domain("https://kitsuneyako.com/manga/?order=popular"),
            "/manga/?order=popular"
        );
        assert_eq!(without_domain("not a url"), "not a url");
    }
}
