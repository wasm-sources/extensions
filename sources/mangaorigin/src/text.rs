use std::sync::LazyLock;

use regex::Regex;

static ARABIC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("[\u{600}-\u{6ff}]").ok());
static SIZE_SEGMENT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/[swh]\d+[^/]*/([^/]+)$").ok());
static SIZE_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"=[swh]\d+[^/=]*$").ok());

pub(crate) fn is_arabic(text: &str) -> bool {
    ARABIC.as_ref().is_some_and(|regex| regex.is_match(text))
}

pub(crate) fn arabic_start(text: &str) -> usize {
    ARABIC
        .as_ref()
        .and_then(|regex| regex.find(text))
        .map_or(text.len(), |found| found.start())
}

pub(crate) fn to_original_size(url: &str) -> String {
    let without_segment = SIZE_SEGMENT.as_ref().map_or_else(
        || url.to_owned(),
        |regex| regex.replace(url, "/s0/$1").into_owned(),
    );
    SIZE_SUFFIX.as_ref().map_or_else(
        || without_segment.clone(),
        |regex| regex.replace(&without_segment, "=s0").into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blogger_image_sizes_are_replaced_with_the_original() {
        assert_eq!(
            to_original_size("https://cdn.example/a/AVvXsE=s72-c"),
            "https://cdn.example/a/AVvXsE=s0"
        );
        assert_eq!(
            to_original_size("https://cdn.example/b/R29vZ2xl/s1600/name.jpg"),
            "https://cdn.example/b/R29vZ2xl/s0/name.jpg"
        );
        assert_eq!(
            to_original_size("https://cdn.example/b/R29vZ2xl/s0/name.jpg"),
            "https://cdn.example/b/R29vZ2xl/s0/name.jpg"
        );
    }

    #[test]
    fn arabic_text_is_detected() {
        assert!(is_arabic("تراجيدي"));
        assert!(!is_arabic("Mizutamari"));
        assert_eq!(arabic_start("Mizutamari تراجيدي"), 11);
        assert_eq!(arabic_start("Mizutamari"), 10);
    }
}
