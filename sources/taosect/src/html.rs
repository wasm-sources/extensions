use std::fmt::Write as _;

use scraper::{Html, Node};
use url::Url;

const BLOCK_TAGS: [&str; 33] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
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
    "th",
];

pub(crate) fn html_text(html: &str) -> String {
    let doc = Html::parse_fragment(html);
    let mut raw = String::new();
    collect_text(doc.root_element(), &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_text(element: scraper::ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        let text = match child.value() {
            Node::Text(text) => Some(text.text.to_string()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        };
        if let Some(text) = text {
            out.push_str(&text);
            continue;
        }
        let Some(name) = child.value().as_element().map(|el| el.name().to_owned()) else {
            continue;
        };
        let block = BLOCK_TAGS.contains(&name.as_str());
        if block {
            out.push(' ');
        }
        if let Some(child_element) = scraper::ElementRef::wrap(child) {
            collect_text(child_element, out);
        }
        if block {
            out.push(' ');
        }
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

pub(crate) fn query_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=%,".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

const NAMED_ENTITIES: [(&str, char); 11] = [
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("hellip", '\u{2026}'),
    ("mdash", '\u{2014}'),
    ("ndash", '\u{2013}'),
    ("rsquo", '\u{2019}'),
    ("lsquo", '\u{2018}'),
];

pub(crate) fn unescape_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let after = &rest[position + 1..];
        let Some(end) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..end];
        if let Some(value) = decode_entity(entity) {
            out.push(value);
            rest = &after[end + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    if let Some(number) = entity.strip_prefix('#') {
        let value = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(value);
    }
    NAMED_ENTITIES
        .iter()
        .find(|(name, _)| *name == entity)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entities_decode_like_jsoup() {
        assert_eq!(unescape_entities("We May Be But&#8230;"), "We May Be But…");
        assert_eq!(unescape_entities("A &amp; B"), "A & B");
        assert_eq!(unescape_entities("&#x2026;"), "…");
        assert_eq!(unescape_entities("plain & text"), "plain & text");
    }

    #[test]
    fn html_text_normalises_whitespace() {
        assert_eq!(html_text("<p>A\n  b</p><p>c</p>"), "A b c");
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://taosect.com/projeto/one-punch-man/"),
            "/projeto/one-punch-man/"
        );
    }

    #[test]
    fn query_encoding_matches_okhttp() {
        assert_eq!(
            query_encode("title,thumbnail,link"),
            "title%2Cthumbnail%2Clink"
        );
        assert_eq!(
            query_encode("Data de criação"),
            "Data%20de%20cria%C3%A7%C3%A3o"
        );
    }
}
