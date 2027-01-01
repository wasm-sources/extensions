const QUERY_SAFE: &[u8] = b"-._~*";

pub(crate) fn encode(raw: &str) -> String {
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
    fn encodes_like_a_okhttp_query_component() {
        assert_eq!(encode("latest"), "latest");
        assert_eq!(encode("Title (A-Z)"), "Title%20%28A-Z%29");
        assert_eq!(encode("x y"), "x%20y");
        assert_eq!(encode("a,b"), "a%2Cb");
        assert_eq!(encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(encode("100%"), "100%25");
        assert_eq!(encode("50%20off"), "50%20off");
        assert_eq!(encode("Nguyên"), "Nguy%C3%AAn");
    }
}
