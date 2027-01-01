use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let base = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid URL {response_url}: {error}")))?;
    let base_selector = selector("base[href]")?;
    Ok(doc
        .select(&base_selector)
        .filter_map(|element| element.attr("href"))
        .filter(|href| !href.trim().is_empty())
        .find_map(|href| base.join(href).ok())
        .unwrap_or(base))
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_default(Into::into)
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    let mut result = String::new();
    append_text(element, &mut result);
    result.trim_matches(|c: char| c <= ' ').to_owned()
}

pub(crate) fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(text).collect::<Vec<_>>().join(" ")
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figure"
            | "figcaption"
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

fn append_text(element: ElementRef<'_>, result: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(value) => {
                for c in value.chars() {
                    match c {
                        '\u{ad}' | '\u{200b}' => {}
                        ' ' | '\r' | '\n' | '\t' | '\x0c' | '\u{a0}' => append_space(result),
                        _ => result.push(c),
                    }
                }
            }
            Node::Element(tag) if tag.name() == "br" => append_space(result),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name());
                if block {
                    append_space(result);
                }
                if let Some(child) = ElementRef::wrap(child) {
                    append_text(child, result);
                }
                if block {
                    append_space(result);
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

fn append_space(result: &mut String) {
    if !result.is_empty() && !result.ends_with(' ') {
        result.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_block_boundaries_and_preserves_inline_words() {
        let doc = Html::parse_fragment("<div><p>a&nbsp; b</p><p><i>c</i>d<br>e</p></div>");
        let element = doc.select(&selector("div").unwrap()).next().unwrap();
        assert_eq!(text(element), "a b cd e");
    }
}
