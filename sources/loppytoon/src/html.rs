use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "audio",
    "blockquote",
    "br",
    "canvas",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "ins",
    "li",
    "main",
    "math",
    "menu",
    "nav",
    "noframes",
    "noscript",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "svg",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "video",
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
        Some(index) => percent_decode(&rest[index..]),
        None => String::new(),
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && bytes[index + 1].is_ascii_hexdigit()
            && bytes[index + 2].is_ascii_hexdigit()
            && let Ok(byte) = u8::from_str_radix(&raw[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
pub fn normalize_thumbnail(raw: &str) -> String {
    let start = 8.min(raw.len());
    match raw.get(start..).and_then(|rest| rest.find("https://")) {
        Some(offset) => raw[start + offset..].to_owned(),
        None => raw.to_owned(),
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
            index += 1;
        } else if byte == b'%' && is_escape(&bytes[index + 1..]) {
            out.push('%');
            index += 1;
        } else {
            out.push('%');
            out.push_str(HEX[usize::from(byte >> 4)]);
            out.push_str(HEX[usize::from(byte & 0x0f)]);
            index += 1;
        }
    }
    out
}

fn is_escape(rest: &[u8]) -> bool {
    rest.len() >= 2 && rest[0].is_ascii_hexdigit() && rest[1].is_ascii_hexdigit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(html: &str, css: &str) -> String {
        let fragment = scraper::Html::parse_fragment(html);
        let selector = Selector::parse(css).unwrap();
        jsoup_text(fragment.select(&selector).next().unwrap())
    }

    #[test]
    fn text_inserts_spaces_at_block_boundaries() {
        assert_eq!(text_of("<p>A<br>B</p>", "p"), "A B");
        assert_eq!(text_of("<div><p>A</p><p>B</p></div>", "div"), "A B");
        assert_eq!(text_of("<div>A<p>B</p>C</div>", "div"), "A BC");
        assert_eq!(text_of("<p><strong>A</strong> B</p>", "p"), "A B");
    }

    #[test]
    fn normalizes_thumbnail_urls_with_a_second_scheme() {
        assert_eq!(
            normalize_thumbnail("https://loppytoonn.com/https://i.ibb.co/x.jpg"),
            "https://i.ibb.co/x.jpg"
        );
        assert_eq!(
            normalize_thumbnail("https:/https://i.ibb.co/x.jpg"),
            "https:/https://i.ibb.co/x.jpg"
        );
        assert_eq!(
            normalize_thumbnail("https://loppytoonn.com/storage/x.jpg"),
            "https://loppytoonn.com/storage/x.jpg"
        );
    }

    #[test]
    fn strips_the_domain() {
        assert_eq!(
            strip_domain("https://loppytoonn.com/truyen/x/chap-1"),
            "/truyen/x/chap-1"
        );
    }

    #[test]
    fn encodes_query_values() {
        assert_eq!(encode_query("Mới nhất"), "M%E1%BB%9Bi%20nh%E1%BA%A5t");
        assert_eq!(encode_query("love"), "love");
    }
}
