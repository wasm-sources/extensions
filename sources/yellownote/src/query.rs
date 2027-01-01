const UNRESERVED: &[u8] = b"-._~";

#[must_use]
pub(crate) fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || UNRESERVED.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_term_is_percent_encoded() {
        assert_eq!(encode_query_component("love me"), "love%20me");
        assert_eq!(encode_query_component("a/b?c"), "a%2Fb%3Fc");
        assert_eq!(encode_query_component("中文"), "%E4%B8%AD%E6%96%87");
    }
}
