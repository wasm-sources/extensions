use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "center",
    "dd",
    "details",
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
    "hgroup",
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

pub fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(element) => {
                if BLOCK_TAGS.contains(&element.name())
                    && out.chars().next_back().is_some_and(|c| !c.is_whitespace())
                {
                    out.push(' ');
                }
                if let Some(element) = ElementRef::wrap(child) {
                    append_text(element, out);
                }
            }
            _ => {}
        }
    }
}

pub fn own_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => raw.push(' '),
            _ => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn text_or_none(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.is_empty()).then_some(text)
}

pub fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve(base, value),
        _ => String::new(),
    }
}

pub fn resolve(base: &Url, value: &str) -> String {
    if value.contains("://") {
        value.to_owned()
    } else {
        base.join(value).map_or_default(Into::into)
    }
}

pub fn strip_domain(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return raw_url.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => String::new(),
    }
}

const QUERY_SAFE: &[u8] = b"-._~*";
const HEX: [&str; 16] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F",
];

pub fn encode_query(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_alphanumeric() || QUERY_SAFE.contains(&byte) {
            out.push(char::from(byte));
        } else if byte == b'%' && is_escape(&bytes[index + 1..]) {
            out.push('%');
        } else {
            out.push('%');
            out.push_str(HEX[usize::from(byte >> 4)]);
            out.push_str(HEX[usize::from(byte & 0x0f)]);
        }
        index += 1;
    }
    out
}

fn is_escape(rest: &[u8]) -> bool {
    rest.len() >= 2 && rest[0].is_ascii_hexdigit() && rest[1].is_ascii_hexdigit()
}

pub fn has_next_page(doc: &Html) -> bool {
    let Ok(selector) = parse_selector("div.next-page a.next, .page-nav a") else {
        return false;
    };
    doc.select(&selector).any(|link| {
        let href = link.attr("href").unwrap_or_default();
        if href.starts_with("javascript") {
            return false;
        }
        link.value()
            .attr("class")
            .is_some_and(|class| class.split(' ').any(|token| token == "next"))
            || jsoup_text(link).to_lowercase().contains("next")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_collapses_whitespace_and_block_boundaries() {
        let fragment = Html::parse_fragment("<li><b>Author(s):</b>\n <a>Mad Snail</a></li>");
        let selector = Selector::parse("li").unwrap();
        let el = fragment.select(&selector).next().unwrap();
        assert_eq!(jsoup_text(el), "Author(s): Mad Snail");
    }

    #[test]
    fn encodes_query_parameter_names_and_values() {
        assert_eq!(encode_query("genres[4 Koma]"), "genres%5B4%20Koma%5D");
        assert_eq!(encode_query("cw"), "cw");
        assert_eq!(encode_query("love"), "love");
    }
}
