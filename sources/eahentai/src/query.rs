use ext_common::api::{Filter, FilterChange, SourceError};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

use crate::API_URL;

pub(crate) const PAGE_SIZE: usize = 42;
pub(crate) const SORT_LATEST: &str = "date_desc";
pub(crate) const SORT_ALL_TIME: &str = "views_alltime";

const SORTS: [(&str, &str); 5] = [
    ("Latest", SORT_LATEST),
    ("Popular today", "views_daily"),
    ("Popular this week", "views_weekly"),
    ("Popular this month", "views_monthly"),
    ("Popular all time", SORT_ALL_TIME),
];
const SEARCH_TYPES: [(&str, &str); 5] = [
    ("Everything", "gallery"),
    ("Artists", "artist"),
    ("Characters", "character"),
    ("Parodies", "series"),
    ("Categories", "albumType"),
];
const QUERY_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'*');

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Sort by", &SORTS, 4),
        Filter::Header {
            name: "Search in only applies to text search".into(),
        },
        select("Search in", &SEARCH_TYPES, 0),
    ]
}

fn select(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.into(),
        values: options.iter().map(|(label, _)| (*label).into()).collect(),
        default,
    }
}

fn selected<'a>(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &'a str)],
    default: &'a str,
) -> Result<&'a str, SourceError> {
    let Some(state) = changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.select_state)
        .next_back()
    else {
        return Ok(default);
    };

    usize::try_from(state)
        .ok()
        .and_then(|index| options.get(index))
        .map(|(_, value)| *value)
        .ok_or_else(|| SourceError::Other(format!(
            "java.lang.ArrayIndexOutOfBoundsException: Index {state} out of bounds for length {}",
            options.len()
        )))
}

pub(crate) fn sort(changes: &[FilterChange]) -> Result<&'static str, SourceError> {
    selected(changes, 0, &SORTS, SORT_ALL_TIME)
}

pub(crate) fn search_type(changes: &[FilterChange]) -> Result<&'static str, SourceError> {
    selected(changes, 2, &SEARCH_TYPES, "gallery")
}

pub(crate) fn browse_url(endpoint: &str, page: i32, sort: Option<&str>) -> String {
    let page = page.wrapping_sub(1);
    let url = format!("{API_URL}/{endpoint}/?page={page}&take={PAGE_SIZE}");
    match sort {
        Some(sort) => format!("{url}&orderby={sort}"),
        None => url,
    }
}

pub(crate) fn search_url(page: i32, query: &str, sort: &str, kind: &str) -> String {
    let page = page.wrapping_sub(1);
    let query = utf8_percent_encode(query, QUERY_COMPONENT);
    format!(
        "{API_URL}/search/v2/?type={kind}&q={query}&take={PAGE_SIZE}&page={page}&orderby={sort}"
    )
}

pub(crate) fn album_id(url: &Url) -> Option<i32> {
    if url.host_str() != Some("eahentai.com") {
        return None;
    }
    let mut segments = url.path_segments()?;
    let route = percent_decode_str(segments.next()?).decode_utf8().ok()?;
    if route != "a" {
        return None;
    }
    percent_decode_str(segments.next()?)
        .decode_utf8()
        .ok()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_search_encodes_query_as_an_okhttp_component() {
        assert_eq!(
            search_url(3, "a + café * ~ /?", SORT_LATEST, "artist"),
            "https://eahentai.com/api/image/search/v2/?type=artist&q=a%20%2B%20caf%C3%A9%20*%20%7E%20%2F%3F&take=42&page=2&orderby=date_desc"
        );
    }

    #[test]
    fn deeplink_uses_decoded_path_segments_and_a_numeric_id() {
        let parse = |url| album_id(&Url::parse(url).unwrap());
        assert_eq!(parse("https://eahentai.com/%61/%2B007/0"), Some(7));
        assert_eq!(parse("https://eahentai.com/a/7%2F0"), None);
        assert_eq!(parse("https://other.example/a/7"), None);
    }
}
