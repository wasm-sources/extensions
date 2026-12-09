const UNRESERVED: &[u8] = b"-._~";
const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[must_use]
pub fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || UNRESERVED.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

#[must_use]
pub fn append_query(url: &str, pairs: &[(&str, String)]) -> String {
    let mut out = url.to_owned();
    let mut separator = if out.contains('?') { '&' } else { '?' };
    for (key, value) in pairs {
        out.push(separator);
        separator = '&';
        out.push_str(key);
        out.push('=');
        out.push_str(&encode_query_component(value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slash_and_a_colon_are_encoded_like_the_site_client() {
        assert_eq!(encode_query_component("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(encode_query_component("a:b,c+d"), "a%3Ab%2Cc%2Bd");
    }

    #[test]
    fn an_empty_value_is_an_empty_string() {
        assert_eq!(encode_query_component(""), "");
    }

    #[test]
    fn pairs_are_appended_to_the_existing_query() {
        assert_eq!(
            append_query(
                "https://api-srv.lemoon.io/api/comic?format=webtoon",
                &[
                    ("keywords", "love me".to_owned()),
                    ("pageNumber", "1".to_owned()),
                ],
            ),
            "https://api-srv.lemoon.io/api/comic?format=webtoon&keywords=love%20me&pageNumber=1"
        );
        assert_eq!(
            append_query("https://example.com", &[("a", "b".to_owned())]),
            "https://example.com?a=b"
        );
    }
}
