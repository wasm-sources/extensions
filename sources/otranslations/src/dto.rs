use std::sync::LazyLock;

use ext_common::api::SManga;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

static WORD_SEPARATOR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").ok());

#[derive(Deserialize)]
pub(crate) struct SeriesEntry {
    pub title: String,
    pub slug: String,
    subtitle: Option<String>,
    origin: Option<String>,
    cover: Option<String>,
    genres: Option<Vec<String>>,
    tags: Option<Vec<String>>,
    authors: Option<Vec<String>>,
    artists: Option<Vec<String>>,
}

impl SeriesEntry {
    #[must_use]
    pub(crate) fn score(&self, word: &str) -> i32 {
        let title = self.title.to_lowercase();
        let matches_any = |values: Vec<&String>| {
            values
                .iter()
                .any(|value| value.to_lowercase().contains(word))
        };
        if title == word {
            100
        } else if title.starts_with(word) {
            60
        } else if search_words(&title).iter().any(|part| part == word) {
            50
        } else if title.contains(word) {
            30
        } else if self
            .subtitle
            .as_ref()
            .is_some_and(|subtitle| subtitle.to_lowercase().contains(word))
        {
            20
        } else if matches_any(
            self.authors
                .iter()
                .flatten()
                .chain(self.artists.iter().flatten())
                .collect(),
        ) {
            15
        } else if matches_any(
            self.genres
                .iter()
                .flatten()
                .chain(self.tags.iter().flatten())
                .chain(self.origin.iter())
                .collect(),
        ) {
            10
        } else {
            0
        }
    }

    #[must_use]
    pub(crate) fn to_smanga(&self, base: &Url) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover
                .as_deref()
                .and_then(|path| base.join(path).ok())
                .map(String::from),
            ..SManga::default()
        }
    }
}

#[must_use]
pub(crate) fn search_words(text: &str) -> Vec<String> {
    let lowered = text.to_lowercase();
    match WORD_SEPARATOR.as_ref() {
        Some(regex) => regex
            .split(&lowered)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
        None => vec![lowered],
    }
}

#[derive(Deserialize)]
pub(crate) struct Trending {
    pub series: Vec<TrendingEntry>,
}

#[derive(Deserialize)]
pub(crate) struct TrendingEntry {
    pub series: String,
}

#[derive(Deserialize)]
pub(crate) struct ReaderProps {
    pub chapter: ReaderChapter,
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapter {
    pub pages: Vec<String>,
}

fn is_int(value: &Value) -> bool {
    value.as_i64().is_some()
}

#[must_use]
pub(crate) fn unwrap_astro(value: &Value) -> Value {
    match value {
        Value::Array(items) => match items.as_slice() {
            [first, second] if is_int(first) => unwrap_astro(second),
            [first] if is_int(first) => Value::Null,
            _ => Value::Array(items.iter().map(unwrap_astro).collect()),
        },
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), unwrap_astro(value)))
                .collect(),
        ),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            other.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn astro_pairs_are_unwrapped() {
        let raw = serde_json::json!([1, [[0, "a"], [0, "b"]]]);
        assert_eq!(unwrap_astro(&raw), serde_json::json!(["a", "b"]));
        assert_eq!(
            unwrap_astro(&serde_json::json!([0, { "pages": [1, [[0, "/x.webp"]]] }])),
            serde_json::json!({ "pages": ["/x.webp"] })
        );
        assert_eq!(
            unwrap_astro(&serde_json::json!([0, 22])),
            serde_json::json!(22)
        );
        assert_eq!(unwrap_astro(&serde_json::json!([0, null])), Value::Null);
    }

    #[test]
    fn search_words_split_on_non_letters() {
        assert_eq!(
            search_words("First Love-Trap!"),
            vec!["first", "love", "trap"]
        );
        assert_eq!(search_words("  "), Vec::<String>::new());
    }

    #[test]
    fn scores_follow_the_site_order() {
        let entry = SeriesEntry {
            title: "First Love Trap".to_owned(),
            slug: "first-love-trap".to_owned(),
            subtitle: Some("첫사랑 함정".to_owned()),
            origin: Some("manhwa".to_owned()),
            cover: None,
            genres: Some(vec!["Romance".to_owned()]),
            tags: None,
            authors: Some(vec!["Someone".to_owned()]),
            artists: None,
        };
        assert_eq!(entry.score("first love trap"), 100);
        assert_eq!(entry.score("first"), 60);
        assert_eq!(entry.score("love"), 50);
        assert_eq!(entry.score("trap"), 50);
        assert_eq!(entry.score("ove"), 30);
        assert_eq!(entry.score("함정"), 20);
        assert_eq!(entry.score("someone"), 15);
        assert_eq!(entry.score("romance"), 10);
        assert_eq!(entry.score("manhwa"), 10);
        assert_eq!(entry.score("zzz"), 0);
    }
}
