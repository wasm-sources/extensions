use std::sync::LazyLock;

use regex::Regex;

static WORD_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9A-Za-z_]+").ok());

struct Extractor<'a> {
    text: &'a str,
    start: usize,
}

impl<'a> Extractor<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, start: 0 }
    }

    fn substring_before(&mut self, delimiter: &str) -> &'a str {
        let Some(index) = self.text[self.start..].find(delimiter) else {
            return "";
        };
        let result = &self.text[self.start..self.start + index];
        self.start += index + delimiter.len();
        result
    }

    fn substring_between(&mut self, left: &str, right: &str) -> &'a str {
        let Some(index) = self.text[self.start..].find(left) else {
            return "";
        };
        let left_index = self.start + index + left.len();
        let Some(right_index) = self.text[left_index..].find(right) else {
            return "";
        };
        let end = left_index + right_index;
        self.start = end + right.len();
        &self.text[left_index..end]
    }
}

fn parse_radix62(text: &str) -> usize {
    let mut result: usize = 0;
    for ch in text.chars() {
        let code = u32::from(ch);
        let digit = if code <= u32::from('9') {
            code - u32::from('0')
        } else if code >= u32::from('a') {
            code - (u32::from('a')) + 10
        } else {
            code - (u32::from('A')) + 36
        };
        result = result
            .saturating_mul(62)
            .saturating_add(usize::try_from(digit).unwrap_or(usize::MAX));
    }
    result
}

#[must_use]
pub(crate) fn unpack(script: &str) -> String {
    let mut whole = Extractor::new(script);
    let packed = whole
        .substring_between("}('", ".split('|'),0,{}))")
        .replace("\\'", "\"");
    let mut parser = Extractor::new(&packed);
    let data = parser.substring_before("',").to_owned();
    if data.is_empty() {
        return String::new();
    }
    let dictionary: Vec<&str> = parser.substring_between("'", "'").split('|').collect();
    let Some(word_re) = WORD_RE.as_ref() else {
        return data;
    };
    word_re
        .replace_all(&data, |captures: &regex::Captures<'_>| {
            let key = captures.get(0).map_or("", |capture| capture.as_str());
            let index = parse_radix62(key);
            match dictionary.get(index) {
                Some(word) if !word.is_empty() => (*word).to_owned(),
                _ => key.to_owned(),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_a_packed_payload() {
        let script = "}('0.1(\"2\",3)',4,5,'a|b|c'.split('|'),0,{}))";
        assert_eq!(unpack(script), "a.b(\"c\",3)");
    }

    #[test]
    fn keeps_unknown_words_and_returns_empty_for_unpacked_input() {
        assert_eq!(unpack("plain"), "");
    }

    #[test]
    fn parses_base62_indexes() {
        assert_eq!(parse_radix62("0"), 0);
        assert_eq!(parse_radix62("9"), 9);
        assert_eq!(parse_radix62("a"), 10);
        assert_eq!(parse_radix62("A"), 36);
        assert_eq!(parse_radix62("10"), 62);
    }
}
