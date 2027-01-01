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

pub(crate) fn cover(url: &str) -> Option<Vec<u8>> {
    let path = url.strip_prefix("http://tachiyomi-lib-textinterceptor/")?;
    let title = percent_encoding::percent_decode_str(path.split('/').next()?).decode_utf8_lossy();
    let width = title.chars().count().max(12) * 24;
    let escaped = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Some(format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {}"><rect width="100%" height="100%" fill="#222"/><text x="50%" y="50%" text-anchor="middle" font-family="sans-serif" font-size="24" fill="white">{escaped}</text></svg>"##,width*3/2).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_title_as_text() {
        let svg = String::from_utf8(cover(&create_url("A & <B>/C", "")).unwrap()).unwrap();
        assert!(svg.contains(">A &amp; &lt;B&gt;/C</text>"));
        assert!(cover("https://example.org/image").is_none());
    }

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
