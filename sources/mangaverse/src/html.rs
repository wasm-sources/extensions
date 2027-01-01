use ext_common::api::SourceError;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn css(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

pub(crate) fn normalize(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '\u{200B}' | '\u{AD}'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn abs_attr(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| decode_non_ascii(url.as_str()))
}

pub(crate) fn path_and_query(absolute: &str) -> String {
    Url::parse(absolute).map_or_else(
        |_| String::new(),
        |url| {
            let path = decode_non_ascii(url.path());
            match url.query() {
                Some(query) => format!("{path}?{query}"),
                None => path,
            }
        },
    )
}

pub(crate) fn encode(url: &str) -> Result<String, SourceError> {
    Url::parse(url)
        .map(String::from)
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn decode_non_ascii(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let escaped = (byte == b'%')
            .then(|| {
                let high = bytes
                    .get(index + 1)
                    .and_then(|byte| (char::from(*byte)).to_digit(16))?;
                let low = bytes
                    .get(index + 2)
                    .and_then(|byte| (char::from(*byte)).to_digit(16))?;
                u8::try_from(high * 16 + low).ok()
            })
            .flatten()
            .filter(|byte| *byte >= 0x80);
        if let Some(byte) = escaped {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}
