use scraper::ElementRef;

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub(crate) fn unescape(raw: &str) -> String {
    let fragment = scraper::Html::parse_fragment(raw);
    jsoup_text(fragment.root_element())
}

const QUERY_SAFE: &[u8] = b"-._~*";

pub(crate) fn encode_query(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    for (index, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii_alphanumeric() || QUERY_SAFE.contains(&byte) {
            out.push(char::from(byte));
        } else if byte == b'%' && bytes.get(index + 1..).is_some_and(is_escape) {
            out.push('%');
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

fn is_escape(rest: &[u8]) -> bool {
    matches!(rest, [hi, lo, ..] if hi.is_ascii_hexdigit() && lo.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_entities_like_jsoup() {
        assert_eq!(
            unescape("Chapter Eleven &#8211; Wet Wild Rumble"),
            "Chapter Eleven – Wet Wild Rumble"
        );
        assert_eq!(unescape("  A \n  B  "), "A B");
        assert_eq!(unescape("A &amp; B"), "A & B");
    }

    #[test]
    fn encodes_the_query_component_like_okhttp() {
        assert_eq!(encode_query("id,name"), "id%2Cname");
        assert_eq!(
            encode_query("2025-08-08T22:07:50"),
            "2025-08-08T22%3A07%3A50"
        );
        assert_eq!(encode_query("this-romantic-world"), "this-romantic-world");
        assert_eq!(encode_query("Chapter"), "Chapter");
        assert_eq!(encode_query("*"), "*");
    }
}
