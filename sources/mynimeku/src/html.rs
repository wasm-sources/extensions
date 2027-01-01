use std::fmt::Write as _;

use scraper::ElementRef;
use url::Url;

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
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

pub(crate) fn canonical_path(path: &str) -> String {
    path.split('/')
        .map(encode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn encode_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"<>^`{}|/\\?#".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_path_encodes_like_okhttp() {
        assert_eq!(
            canonical_path("/chapter/iribitari-gal-ni-ma〇ko-tsukawasete-morau/"),
            "/chapter/iribitari-gal-ni-ma%E3%80%87ko-tsukawasete-morau/"
        );
        assert_eq!(
            canonical_path("/full-list/mix/j:love~o:popular~t:MANGA,MANHWA/"),
            "/full-list/mix/j:love~o:popular~t:MANGA,MANHWA/"
        );
        assert_eq!(canonical_path("/a b/c"), "/a%20b/c");
    }

    #[test]
    fn strip_domain_decodes_the_path() {
        assert_eq!(
            strip_domain("https://www.mynimeku.com/komik/ma%e3%80%87ko/"),
            "/komik/ma〇ko/"
        );
        assert_eq!(
            strip_domain("https://www.mynimeku.com/komik/x/?q=a%20b"),
            "/komik/x/?q=a b"
        );
    }
}
