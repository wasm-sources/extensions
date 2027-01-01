use std::fmt::Write as _;

use ext_common::api::Filter;

pub(crate) const BASE_URL: &str = "https://www.yurivan.com";
pub(crate) const PAGE_SIZE: i32 = 30;
pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const SORTS: &[(&str, Option<&str>)] = &[
    ("Default", None),
    ("Relevance", Some("relevance")),
    ("Latest updates", Some("fresh")),
    ("Newest", Some("new")),
    ("Most viewed", Some("top")),
    ("Top this week", Some("top7d")),
    ("Top this month", Some("top30d")),
    ("Top rated", Some("top_rated")),
    ("Oldest", Some("oldest")),
];

fn encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn sort_value(state: i32) -> Option<&'static str> {
    usize::try_from(state)
        .ok()
        .and_then(|index| SORTS.get(index))
        .and_then(|(_, value)| *value)
}

#[must_use]
pub(crate) fn story_feed_url(
    page: i32,
    sort: Option<&str>,
    query: &str,
    tags: &[String],
    excluded_tags: &[String],
) -> String {
    let offset = (page - 1) * PAGE_SIZE;
    let mut url =
        format!("{BASE_URL}/api/story-feed?type=gallery&limit={PAGE_SIZE}&offset={offset}");
    if let Some(sort) = sort {
        let _formatted = write!(url, "&sort={}", encode(sort));
    }
    let query = query.trim();
    if !query.is_empty() {
        let _formatted = write!(url, "&search={}", encode(query));
    }
    if !tags.is_empty() {
        let _formatted = write!(url, "&tag={}", encode(&tags.join(",")));
    }
    if !excluded_tags.is_empty() {
        let _formatted = write!(url, "&exclude_tag={}", encode(&excluded_tags.join(",")));
    }
    url
}

#[must_use]
pub(crate) fn chapter_read_url(story_id: &str, chapter_index: i64) -> String {
    format!(
        "{BASE_URL}/story/{story_id}/read?chapter={}",
        chapter_index + 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_feed_urls_follow_the_kotlin_parameter_order() {
        assert_eq!(
            story_feed_url(1, Some("top"), "", &[], &[]),
            "https://www.yurivan.com/api/story-feed?type=gallery&limit=30&offset=0&sort=top"
        );
        assert_eq!(
            story_feed_url(2, None, " love ", &[], &[]),
            "https://www.yurivan.com/api/story-feed?type=gallery&limit=30&offset=30&search=love"
        );
        assert_eq!(
            story_feed_url(1, Some("top7d"), "", &["a".to_owned()], &["b".to_owned()]),
            "https://www.yurivan.com/api/story-feed?type=gallery&limit=30&offset=0&sort=top7d&tag=a&exclude_tag=b"
        );
    }

    #[test]
    fn sorts_map_states_to_the_api_values() {
        assert_eq!(sort_value(0), None);
        assert_eq!(sort_value(1), Some("relevance"));
        assert_eq!(sort_value(8), Some("oldest"));
        assert_eq!(sort_value(9), None);
        assert_eq!(
            chapter_read_url("s", 11),
            "https://www.yurivan.com/story/s/read?chapter=12"
        );
    }
}
