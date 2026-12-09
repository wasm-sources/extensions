const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn needs_encoding(byte: u8) -> bool {
    !(0x20..0x7F).contains(&byte)
        || matches!(
            byte,
            b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'%'
        )
}

pub fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if needs_encoding(byte) {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0F)]));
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
    fn escapes_the_query_component_set() {
        assert_eq!(query_encode("-datetime_updated"), "-datetime_updated");
        assert_eq!(query_encode("a b"), "a%20b");
        assert_eq!(query_encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(query_encode("50%"), "50%25");
        assert_eq!(query_encode("it's"), "it%27s");
        assert_eq!(query_encode("中"), "%E4%B8%AD");
        assert_eq!(query_encode("a+b"), "a+b");
        assert_eq!(query_encode(""), "");
    }
}
