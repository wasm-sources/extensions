use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[must_use]
pub(crate) fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

fn is_jsoup_whitespace(character: char) -> bool {
    matches!(
        character,
        ' ' | '\t' | '\n' | '\r' | '\u{000C}' | '\u{00A0}'
    )
}

fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if is_jsoup_whitespace(character) {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(character);
        }
    }
    out
}

#[must_use]
pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

#[must_use]
pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|node| match node.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(node) if node.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

#[must_use]
pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let raw = element.value().attr(attribute)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(Into::into)
}

pub(crate) fn select_text(
    document: &scraper::Html,
    css: &str,
) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(document.select(&selector).next().map(jsoup_text))
}

pub(crate) fn select_mandatory_text(
    document: &scraper::Html,
    css: &str,
) -> Result<String, SourceError> {
    select_text(document, css)?.ok_or_else(|| SourceError::Other(format!("missing element {css}")))
}

pub(crate) fn detail_value<'a>(
    document: &'a scraper::Html,
    label: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(".book-info--detail dt")?;
    for term in document.select(&selector) {
        if jsoup_text(term).contains(label) {
            return Ok(term.next_siblings().find_map(ElementRef::wrap));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element_from(html: &str) -> scraper::Html {
        scraper::Html::parse_fragment(html)
    }

    #[test]
    fn normalize_keeps_full_width_spaces() {
        assert_eq!(normalize("  a \n b  "), "a b");
        assert_eq!(normalize("８\u{3000}（x）"), "８\u{3000}（x）");
        assert_eq!(normalize("a\u{00A0}\u{00A0}b"), "a b");
    }

    #[test]
    fn own_text_skips_child_elements() {
        let document = element_from("<a>白川蟻ん<span>（しらかわぎん）</span></a>");
        let anchor = document
            .select(&parse_selector("a").unwrap())
            .next()
            .unwrap();
        assert_eq!(own_text(anchor), "白川蟻ん");
        assert_eq!(jsoup_text(anchor), "白川蟻ん（しらかわぎん）");
    }

    #[test]
    fn abs_url_resolves_relative_and_ignores_blank() {
        let base = Url::parse("https://comic.k-manga.jp/rank/").unwrap();
        let document = element_from("<a href=\"/title/1/pv\">x</a><a href=\" \">y</a>");
        let selector = parse_selector("a").unwrap();
        let mut links = document.select(&selector);
        let first = links.next().unwrap();
        assert_eq!(
            abs_url(&base, first, "href").as_deref(),
            Some("https://comic.k-manga.jp/title/1/pv")
        );
        let second = links.next().unwrap();
        assert_eq!(abs_url(&base, second, "href"), None);
    }
}
