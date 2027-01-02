use std::sync::LazyLock;

use regex::Regex;

static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\w+").ok());

pub(crate) fn unpack(script: &str) -> String {
    let Some((_, rest)) = script.split_once("}('") else {
        return String::new();
    };
    let Some((packed, _)) = rest.split_once(".split('|'),0,{}))") else {
        return String::new();
    };
    let packed = packed.replace("\\'", "\"");
    let Some((data, tail)) = packed.split_once("',") else {
        return String::new();
    };
    if data.is_empty() {
        return String::new();
    }
    let radix = tail
        .split(',')
        .next()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&r| (2..=62).contains(&r))
        .unwrap_or(62);
    let Some((_, tail)) = tail.split_once('\'') else {
        return String::new();
    };
    let Some((dictionary, _)) = tail.split_once('\'') else {
        return String::new();
    };
    let dictionary: Vec<&str> = dictionary.split('|').collect();
    let Some(word_re) = WORD.as_ref() else {
        return String::new();
    };
    word_re
        .replace_all(data, |caps: &regex::Captures<'_>| {
            let key = caps.get(0).map_or("", |m| m.as_str());
            parse_radix(key, radix)
                .and_then(|idx| dictionary.get(idx).copied())
                .filter(|word| !word.is_empty())
                .unwrap_or(key)
                .to_owned()
        })
        .into_owned()
}

fn parse_radix(word: &str, radix: usize) -> Option<usize> {
    word.bytes().try_fold(0_usize, |acc, byte| {
        let digit = match byte {
            b'0'..=b'9' => usize::from(byte - b'0'),
            b'a'..=b'z' => usize::from(byte - b'a') + 10,
            b'A'..=b'Z' => usize::from(byte - b'A') + 36,
            _ => return None,
        };
        if digit >= radix {
            return None;
        }
        acc.checked_mul(radix)?.checked_add(digit)
    })
}
