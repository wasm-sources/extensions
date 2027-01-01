use std::fmt::Write;

const HOST: &str = "tachiyomi-lib-textinterceptor";
const ALLOWED: &str = "_-!.~'()*";

pub(crate) fn create_url(title: &str, text: &str) -> String {
    format!("http://{HOST}/{}/{}", encode(title), encode(text))
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ALLOWED.contains(ch) {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for byte in ch.encode_utf8(&mut buf).as_bytes() {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_the_android_helper() {
        assert_eq!(
            create_url(
                "Author's notes",
                "Later when he returns to slaughter he's way more chill about it."
            ),
            "http://tachiyomi-lib-textinterceptor/Author's%20notes/Later%20when%20he%20returns%20to%20slaughter%20he's%20way%20more%20chill%20about%20it."
        );
        assert_eq!(create_url("", ""), "http://tachiyomi-lib-textinterceptor//");
        assert_eq!(encode("a+b&c=d"), "a%2Bb%26c%3Dd");
        assert_eq!(encode("é"), "%C3%A9");
    }
}
