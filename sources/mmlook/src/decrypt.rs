use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ext_common::api::SourceError;
use regex::Regex;

static WORD_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?-u:\w+)").ok());

struct SubstringExtractor<'a> {
    text: &'a str,
    start: usize,
}

impl<'a> SubstringExtractor<'a> {
    const fn new(text: &'a str) -> Self {
        Self { text, start: 0 }
    }

    fn substring_before(&mut self, needle: &str) -> &'a str {
        let Some(rel) = self.text[self.start..].find(needle) else {
            return "";
        };
        let end = self.start + rel;
        let out = &self.text[self.start..end];
        self.start = end + needle.len();
        out
    }

    fn substring_between(&mut self, left: &str, right: &str) -> &'a str {
        let Some(rel_left) = self.text[self.start..].find(left) else {
            return "";
        };
        let left_end = self.start + rel_left + left.len();
        let Some(rel_right) = self.text[left_end..].find(right) else {
            return "";
        };
        let right_start = left_end + rel_right;
        self.start = right_start + right.len();
        &self.text[left_end..right_start]
    }
}

pub(crate) fn unpack(script: &str) -> String {
    let mut outer = SubstringExtractor::new(script);
    let packed = outer
        .substring_between("}('", ".split('|'),0,{}))")
        .replace("\\'", "\"");
    let mut parser = SubstringExtractor::new(&packed);
    let data = parser.substring_before("',");
    if data.is_empty() {
        return String::new();
    }
    let dictionary: Vec<&str> = parser.substring_between("'", "'").split('|').collect();
    let Some(re) = WORD_RE.as_ref() else {
        return data.to_owned();
    };
    re.replace_all(data, |caps: &regex::Captures<'_>| {
        let key = &caps[0];
        let Some(index) = parse_radix62(key) else {
            return key.to_owned();
        };
        match dictionary.get(index) {
            Some(entry) if !entry.is_empty() => (*entry).to_owned(),
            _ => key.to_owned(),
        }
    })
    .into_owned()
}

fn parse_radix62(s: &str) -> Option<usize> {
    let mut result: usize = 0;
    for byte in s.bytes() {
        let digit = if byte <= b'9' {
            byte.checked_sub(b'0')?
        } else if byte >= b'a' {
            byte.checked_sub(b'a')?.checked_add(10)?
        } else {
            byte.checked_sub(b'A')?.checked_add(36)?
        };
        result = result.checked_mul(62)?.checked_add(usize::from(digit))?;
    }
    Some(result)
}

fn decode_base64_lenient(input: &[u8]) -> Result<Vec<u8>, SourceError> {
    let cleaned: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    STANDARD
        .decode(&cleaned)
        .or_else(|_| {
            let trimmed = cleaned
                .iter()
                .copied()
                .take_while(|&b| b != b'=')
                .collect::<Vec<_>>();
            STANDARD_NO_PAD.decode(trimmed)
        })
        .map_err(|error| SourceError::Other(format!("base64 decode failed: {error}")))
}

pub(crate) fn decrypt(data: &str, index: i32) -> Result<String, SourceError> {
    let key: &[u8] = match index {
        0 => b"smkhy258",
        1 => b"smkd95fv",
        2 => b"md496952",
        3 => b"cdcsdwq",
        4 => b"vbfsa256",
        5 => b"cawf151c",
        6 => b"cd56cvda",
        7 => b"8kihnt9",
        8 => b"dso15tlo",
        9 => b"5ko6plhy",
        _ => return Err(SourceError::Other(format!("Unknown index: {index}"))),
    };
    let mut bytes = decode_base64_lenient(data.as_bytes())?;
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte ^= *key
            .get(i % key.len())
            .ok_or_else(|| SourceError::Other("invalid key index".to_owned()))?;
    }
    let decoded = decode_base64_lenient(&bytes)?;
    String::from_utf8(decoded)
        .map_err(|error| SourceError::Other(format!("invalid utf8 after decrypt: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacker_replaces_radix62_tokens() {
        let script = r"eval(function(p,a,c,k,e,d){return p}('0 1=\'2\'',3,3,'var|__c0rst96|hello'.split('|'),0,{}))";
        assert_eq!(unpack(script), "var __c0rst96=\"hello\"");
    }

    #[test]
    fn decrypt_reverses_double_base64_and_xor() {
        let plain = r#"["https://example.com/1.jpg"]"#;
        let inner = STANDARD.encode(plain);
        let key = b"smkd95fv";
        let xored: Vec<u8> = inner
            .as_bytes()
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ *key.get(i % key.len()).unwrap())
            .collect();
        let outer = STANDARD.encode(xored);
        assert_eq!(decrypt(&outer, 1).unwrap(), plain);
        assert!(decrypt(&outer, 42).is_err());
    }
}
