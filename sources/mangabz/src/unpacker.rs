use std::sync::LazyLock;

use regex::Regex;

pub(crate) struct SubstringExtractor<'a> {
    text: &'a str,
    start: usize,
}

impl<'a> SubstringExtractor<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text, start: 0 }
    }

    pub(crate) fn substring_before(&mut self, pattern: &str) -> String {
        let Some(index) = self.text[self.start..].find(pattern) else {
            return String::new();
        };
        let result = self.text[self.start..self.start + index].to_owned();
        self.start += index + pattern.len();
        result
    }

    pub(crate) fn substring_between(&mut self, left: &str, right: &str) -> String {
        let Some(index) = self.text[self.start..].find(left) else {
            return String::new();
        };
        let left_index = self.start + index + left.len();
        let Some(right_index) = self.text[left_index..].find(right) else {
            return String::new();
        };
        let end = left_index + right_index;
        self.start = end + right.len();
        self.text[left_index..end].to_owned()
    }
}

static WORD_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("[A-Za-z0-9_]+").ok());

pub(crate) fn unpack(script: &str) -> String {
    let packed = SubstringExtractor::new(script)
        .substring_between("}('", ".split('|'),0,{}))")
        .replace("\\'", "\"");
    let mut parser = SubstringExtractor::new(&packed);
    let data = parser.substring_before("',");
    if data.is_empty() {
        return String::new();
    }
    let dictionary_text = parser.substring_between("'", "'");
    let dictionary: Vec<&str> = dictionary_text.split('|').collect();
    let Some(word_re) = WORD_RE.as_ref() else {
        return data;
    };
    word_re
        .replace_all(&data, |caps: &regex::Captures<'_>| {
            let key = &caps[0];
            match dictionary.get(parse_radix62(key)) {
                Some(word) if !word.is_empty() => (*word).to_owned(),
                _ => key.to_owned(),
            }
        })
        .into_owned()
}

fn parse_radix62(value: &str) -> usize {
    let mut result: usize = 0;
    for ch in value.chars() {
        let code = u32::from(ch);
        let digit = if code <= u32::from(b'9') {
            code.wrapping_sub(u32::from(b'0'))
        } else if code >= u32::from(b'a') {
            code.wrapping_sub(u32::from(b'a') - 10)
        } else {
            code.wrapping_sub(u32::from(b'A') - 36)
        };
        result = result
            .wrapping_mul(62)
            .wrapping_add(usize::try_from(digit).unwrap_or(usize::MAX));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(data: &str, dictionary: &[&str]) -> String {
        let size = dictionary.len();
        format!(
            "eval(p,a,c,k,e,d){{return p}}('{data}',{size},{size},'{}'.split('|'),0,{{}}))",
            dictionary.join("|")
        )
    }

    #[test]
    fn unpack_replaces_words_with_the_dictionary_entries() {
        let mut dictionary = [""; 25];
        dictionary[2] = "var";
        dictionary[7] = "pix";
        dictionary[15] = "com";
        dictionary[16] = "https";
        dictionary[17] = "mangabz";
        dictionary[19] = "image";
        dictionary[23] = "return";
        let data = r#"2 7="g://j.h.f";n 3;2 1=4;"#;
        assert_eq!(
            unpack(&packed(data, &dictionary)),
            r#"var pix="https://image.mangabz.com";return 3;var 1=4;"#
        );
    }

    #[test]
    fn unpack_leaves_out_of_range_and_empty_entries_alone() {
        assert_eq!(unpack(&packed("0 z", &[""])), "0 z");
        assert_eq!(unpack(&packed("1 a", &["", "var"])), "var a");
    }

    #[test]
    fn unpack_returns_empty_without_a_payload() {
        assert_eq!(unpack("no packed script here"), "");
    }

    #[test]
    fn substring_extractor_moves_past_the_delimiter() {
        let mut extractor = SubstringExtractor::new("a[b]c[d]");
        assert_eq!(extractor.substring_between("[", "]"), "b");
        assert_eq!(extractor.substring_between("[", "]"), "d");
        assert_eq!(extractor.substring_before("]"), "");
    }

    #[test]
    fn radix62_matches_the_packer_alphabet() {
        assert_eq!(parse_radix62("0"), 0);
        assert_eq!(parse_radix62("9"), 9);
        assert_eq!(parse_radix62("a"), 10);
        assert_eq!(parse_radix62("b"), 11);
        assert_eq!(parse_radix62("A"), 36);
        assert_eq!(parse_radix62("10"), 62);
    }
}
