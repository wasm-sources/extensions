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
pub fn append_query(url: &str, pairs: &[(String, String)]) -> String {
    let mut out = url.to_owned();
    let mut separator = if out.contains('?') { '&' } else { '?' };
    for (key, value) in pairs {
        out.push(separator);
        separator = '&';
        out.push_str(&encode_query_component(key));
        out.push('=');
        out.push_str(&encode_query_component(value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_url_keeps_the_parameter_order() {
        assert_eq!(
            append_query(
                "https://naisho.moe/g",
                &[
                    ("search".to_owned(), "love".to_owned()),
                    ("lang".to_owned(), "gb".to_owned()),
                    ("cats[0]".to_owned(), "3".to_owned()),
                    ("tags[0][name]".to_owned(), "female:glasses".to_owned()),
                    ("tags[0][excluded]".to_owned(), "0".to_owned()),
                ],
            ),
            "https://naisho.moe/g?search=love&lang=gb&cats%5B0%5D=3&tags%5B0%5D%5Bname%5D=female%3Aglasses&tags%5B0%5D%5Bexcluded%5D=0"
        );
    }
}
