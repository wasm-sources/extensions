use std::fmt::Write as _;

use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn whole_text(el: ElementRef<'_>) -> String {
    el.text().collect()
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn first_named<'a>(root: ElementRef<'a>, name: &str) -> Option<ElementRef<'a>> {
    root.descendants()
        .filter_map(ElementRef::wrap)
        .find(|el| el.value().name() == name)
}

pub(crate) fn strip_domain(raw: &str) -> String {
    let normalized = raw.replace(' ', "+");
    Url::parse(&normalized).map_or_else(
        |_| raw.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).and_then(|byte| hex_digit(*byte)),
                bytes.get(index + 2).and_then(|byte| hex_digit(*byte)),
            )
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[must_use]
pub(crate) fn encode_query_component(raw: &str) -> String {
    const ENCODED: &str = " \"':;<=>@[]^`{}|/\\?#&!$(),~";
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if !(0x20..0x7f).contains(&byte) || ENCODED.as_bytes().contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_components_like_okhttp() {
        assert_eq!(encode_query_component("love"), "love");
        assert_eq!(encode_query_component("漫画"), "%E6%BC%AB%E7%94%BB");
        assert_eq!(encode_query_component("a b&c"), "a%20b%26c");
        assert_eq!(
            encode_query_component("gallery:me/2 (a)*"),
            "gallery%3Ame%2F2%20%28a%29*"
        );
    }

    #[test]
    fn strips_the_domain_from_absolute_urls() {
        assert_eq!(
            strip_domain("https://www.deviantart.com/someone/art/Title-42"),
            "/someone/art/Title-42"
        );
        assert_eq!(
            strip_domain("https://www.deviantart.com/someone/gallery/all?x=1"),
            "/someone/gallery/all?x=1"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
        assert_eq!(
            strip_domain("https://www.deviantart.com/me/art/%5Bx%5D-a%7Cb-1"),
            "/me/art/[x]-a|b-1"
        );
    }

    #[test]
    fn normalizes_text_like_jsoup() {
        let doc = scraper::Html::parse_document("<p>  a \n b  </p>");
        let sel = Selector::parse("p").unwrap();
        let element = doc.select(&sel).next().unwrap();
        assert_eq!(jsoup_text(element), "a b");
        assert_eq!(whole_text(element), "  a \n b  ");
    }
}
