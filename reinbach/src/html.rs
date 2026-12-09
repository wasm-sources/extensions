use scraper::ElementRef;

pub fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn unescape(raw: &str) -> String {
    let fragment = scraper::Html::parse_fragment(raw);
    jsoup_text(fragment.root_element())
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
