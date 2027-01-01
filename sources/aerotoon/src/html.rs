use std::fmt::Write;

use url::Url;

const UNRESERVED_EXTRA: &str = "-._~!$'()*,;:@/?";

#[must_use]
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || UNRESERVED_EXTRA.contains(character) {
            out.push(character);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

#[must_use]
pub(crate) fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_encode_spaces_and_keep_commas() {
        assert_eq!(encode_component("love"), "love");
        assert_eq!(encode_component("Sci-Fi"), "Sci-Fi");
        assert_eq!(encode_component("Slice of Life"), "Slice%20of%20Life");
        assert_eq!(encode_component("Fantasy,Mystery"), "Fantasy,Mystery");
        assert_eq!(encode_component("Bölüm"), "B%C3%B6l%C3%BCm");
        assert_eq!(encode_component("a&b=c"), "a%26b%3Dc");
    }

    #[test]
    fn http_url_accepts_only_web_schemes() {
        assert!(http_url("https://aerotoon.vercel.app/seri/35").is_some());
        assert!(http_url("aerotoon.vercel.app").is_none());
        assert!(http_url("love").is_none());
    }
}
