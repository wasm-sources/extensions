use std::sync::LazyLock;

use regex::Regex;

static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_]+").ok());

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
        let result = &self.text[left_index..left_index + right_index];
        self.start = left_index + right_index + right.len();
        result
    }
}

fn parse_radix62(word: &str) -> u32 {
    let mut result = 0_u32;
    for ch in word.chars() {
        let value = match ch {
            '0'..='9' => u32::from(ch) - u32::from('0'),
            'a'..='z' => u32::from(ch) - (u32::from('a') - 10),
            _ => u32::from(ch) - (u32::from('A') - 36),
        };
        result = result.saturating_mul(62).saturating_add(value);
    }
    result
}

pub(crate) fn unpack(script: &str) -> String {
    let packed = Extractor::new(script)
        .substring_between("}('", ".split('|'),0,{}))")
        .replace("\\'", "\"");
    let mut parser = Extractor::new(&packed);
    let data = parser.substring_before("',");
    if data.is_empty() {
        return String::new();
    }
    let dictionary: Vec<&str> = parser.substring_between("'", "'").split('|').collect();
    let Some(pattern) = WORD.as_ref() else {
        return data.to_owned();
    };
    pattern
        .replace_all(data, |word: &regex::Captures<'_>| {
            let key = word.get(0).map_or("", |found| found.as_str());
            let index = parse_radix62(key);
            dictionary
                .get(usize::try_from(index).unwrap_or(usize::MAX))
                .filter(|replacement| !replacement.is_empty())
                .map_or_else(|| key.to_owned(), |replacement| (*replacement).to_owned())
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_words_from_the_dictionary() {
        let script = "eval(function(p,a,c,k,e,d){e=function(c){return c};if(!''.replace(/^/,String))\
                      {while(c--){d[e(c)]=k[c]||e(c)}k=[function(e){return d[e]}];e=function(){return'\\\\w+'}\
                      ;c=1};while(c--){if(k[c]){p=p.replace(new RegExp('\\\\b'+e(c)+'\\\\b','g'),k[c])}}\
                      return p}('0 1 2',3,3,'x|y|z'.split('|'),0,{}))";
        assert_eq!(unpack(script), "x y z");
    }

    #[test]
    fn keeps_words_outside_the_dictionary() {
        let script = "}('0 10',2,2,'x|y'.split('|'),0,{}))";
        assert_eq!(unpack(script), "x 10");
    }

    #[test]
    fn reads_radix62_digits() {
        assert_eq!(parse_radix62("0"), 0);
        assert_eq!(parse_radix62("9"), 9);
        assert_eq!(parse_radix62("a"), 10);
        assert_eq!(parse_radix62("z"), 35);
        assert_eq!(parse_radix62("A"), 36);
        assert_eq!(parse_radix62("10"), 62);
    }

    #[test]
    fn returns_empty_for_unpacked_scripts() {
        assert_eq!(unpack("var x = 1;"), "");
    }
}
