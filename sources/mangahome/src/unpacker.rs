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
            radix62(key)
                .and_then(|idx| dictionary.get(idx).copied())
                .filter(|word| !word.is_empty())
                .unwrap_or(key)
                .to_owned()
        })
        .into_owned()
}

fn radix62(word: &str) -> Option<usize> {
    word.bytes().try_fold(0_usize, |acc, byte| {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'z' => byte - b'a' + 10,
            b'A'..=b'Z' => byte - b'A' + 36,
            _ => return None,
        };
        acc.checked_mul(62)?.checked_add(usize::from(digit))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpack_substitutes_radix62_dictionary_entries() {
        let script =
            "eval(function(p,a,c,k,e,d){}('0 1 2 \\'3\\'',62,4,'var|pix||ok'.split('|'),0,{}))";
        assert_eq!(unpack(script), "var pix 2 \"ok\"");
    }

    #[test]
    fn unpack_returns_empty_on_unpacked_input() {
        assert_eq!(unpack("not packed"), "");
    }
}
