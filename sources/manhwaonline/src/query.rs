use crate::BASE_URL;
use crate::filters::SearchState;

use std::fmt::Write;

const ENCODED: &[u8] = b" !\"#$&'(),/:;<=>?@[]\\^`{|}~";

#[must_use]
pub(crate) fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte <= 0x20 || byte >= 0x7f || ENCODED.contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

#[must_use]
pub(crate) fn list_url(page: i32, query: &str, state: &SearchState) -> String {
    let mut url = format!("{BASE_URL}/manga/");
    if page > 1 {
        let _formatted = write!(url, "page/{page}/");
    }
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    let query = query.trim();
    if !query.is_empty() {
        pairs.push(("s", query));
    }
    pairs.extend(state.params());
    if !pairs.is_empty() {
        let encoded: Vec<String> = pairs
            .iter()
            .map(|(key, value)| format!("{}={}", query_component(key), query_component(value)))
            .collect();
        url.push('?');
        url.push_str(&encoded.join("&"));
    }
    url
}

#[cfg(test)]
mod tests {
    use ext_common::api::{FilterChange, TriState};

    use super::*;
    use crate::filters::{latest_state, popular_state};

    #[test]
    fn popular_list_sorts_by_views_on_the_first_page() {
        assert_eq!(
            list_url(1, "", &popular_state()),
            "https://manhwa-online.com/manga/?m_orderby=views"
        );
    }

    #[test]
    fn later_pages_and_queries_go_in_the_path_and_query() {
        assert_eq!(
            list_url(2, " love ", &popular_state()),
            "https://manhwa-online.com/manga/page/2/?s=love&m_orderby=views"
        );
        assert_eq!(
            list_url(1, "", &latest_state()),
            "https://manhwa-online.com/manga/?m_orderby=latest"
        );
    }

    #[test]
    fn genre_and_checkbox_filters_encode_their_keys() {
        let changes = [
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 6,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let state = SearchState::from_changes(&changes);
        assert_eq!(
            list_url(1, "", &state),
            "https://manhwa-online.com/manga/?m_orderby=views&type%5B%5D=manhwa&genre_ex%5B%5D=manhwa-accion"
        );
    }
}
