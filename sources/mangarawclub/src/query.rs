const QUERY_SAFE: &[u8] = b"-._~*";

const HEX: [&str; 16] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F",
];

pub fn encode(raw: &str) -> String {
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
