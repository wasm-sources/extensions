use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

static SEARCH_PUNCTUATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"[`~!@#$%^&*()_|+\-=?;:'",.<>{}\[\]\\/]"#).ok());
static WHITESPACE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[ \t\n\x0B\f\r]+").ok());

fn strip_combining_marks(input: &str) -> String {
    input
        .nfd()
        .filter(|ch| unicode_normalization::char::canonical_combining_class(*ch) == 0)
        .collect()
}

pub fn search_key(query: &str) -> String {
    let normalized = strip_combining_marks(query);
    let spaced = SEARCH_PUNCTUATION
        .as_ref()
        .map_or(normalized.clone(), |re| {
            re.replace_all(&normalized, " ").into_owned()
        });
    let trimmed = spaced.trim();
    let words: Vec<&str> = WHITESPACE.as_ref().map_or_else(
        || trimmed.split(' ').collect(),
        |re| re.split(trimmed).collect(),
    );
    words.join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_joined_by_dashes() {
        assert_eq!(search_key("love"), "love");
        assert_eq!(search_key("  big   tits "), "big-tits");
        assert_eq!(search_key("a+b"), "a-b");
    }

    #[test]
    fn punctuation_becomes_a_space_and_runs_collapse() {
        assert_eq!(search_key("Foxy's!"), "Foxy-s");
        assert_eq!(search_key("#tag, (x)"), "tag-x");
    }

    #[test]
    fn accents_are_stripped_but_letters_are_kept() {
        assert_eq!(search_key("Café Münster"), "Cafe-Munster");
    }

    #[test]
    fn nothing_left_is_an_empty_key() {
        assert_eq!(search_key(""), "");
        assert_eq!(search_key("?!"), "");
    }
}
