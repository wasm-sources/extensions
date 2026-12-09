use ext_common::api::{Filter, FilterChange};

pub const LATEST_DEFAULT_SORT_BY_STATE: usize = 3;
pub const POPULAR_DEFAULT_SORT_BY_STATE: usize = 0;

pub const LATEST_REQUEST_TYPE: &str = "Latest";
pub const POPULAR_REQUEST_TYPE: &str = "Popular";
pub const SEARCH_REQUEST_TYPE: &str = "Search";

pub const SORT_BY: &[(&str, &str, &str)] = &[
    (POPULAR_REQUEST_TYPE, "Total Views", "totalcount_1"),
    (POPULAR_REQUEST_TYPE, "Views Today", "daycount"),
    (POPULAR_REQUEST_TYPE, "Last Viewed", "timestamp"),
    (LATEST_REQUEST_TYPE, "Date Posted", "created"),
    (LATEST_REQUEST_TYPE, "Date Updated", "changed"),
    (SEARCH_REQUEST_TYPE, "Relevance", "search_api_relevance"),
    (SEARCH_REQUEST_TYPE, "Author", "author"),
];

pub const SORT_ORDERS: &[(&str, &str)] = &[("Descending", "DESC"), ("Ascending", "ASC")];

pub const POPULAR_TYPES: &[(&str, &str)] = &[
    ("Comics", "1"),
    ("Hentai Manga", "2"),
    ("Cartoon Pictures", "3"),
    ("Hentai Pictures", "4"),
    ("Rule 63", "10"),
    ("Author Albums", "11"),
];

pub const LATEST_TYPES: &[(&str, &str)] = &[
    ("Comics", "1"),
    ("Hentai Manga", "2"),
    ("Cartoon Pictures", "3"),
    ("Hentai Pictures", "4"),
    ("Author Albums", "10"),
];

pub const SEARCH_TYPES: &[(&str, &str)] = &[
    ("Comics", "1"),
    ("Hentai Manga", "2"),
    ("Gay Comics", "3"),
    ("Cartoon Pictures", "4"),
    ("Hentai Pictures", "5"),
    ("Rule 63", "11"),
    ("Humor", "13"),
];

pub const TEXT_FILTERS: &[(&str, &str)] = &[
    ("Comic Tags", "category"),
    ("Comic Characters", "characters"),
    ("Comic Authors", "authors_comics"),
    ("Comic Sections", "comics"),
    ("Manga Categories", "category_hentai"),
    ("Manga Characters", "characters_hentai"),
    ("Manga Authors", "authors_hentai_comics"),
    ("Manga Sections", "hentai_manga"),
    ("Picture Authors", "authors_albums"),
    ("Picture Sections", "pictures"),
    ("Hentai Sections", "hentai"),
    ("Rule 63 Sections", "rule_63"),
    ("Gay Tags", "category_gay"),
];

const TEXT_FILTER_OFFSET: i32 = 12;

fn labels(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

#[must_use]
pub fn filter_list(sort_by_state: usize) -> Vec<Filter> {
    let sort_values = SORT_BY
        .iter()
        .map(|(request_type, label, _)| format!("[{request_type}] {label}"))
        .collect();
    let mut filters = vec![
        Filter::Header {
            name: "Text search only works with Relevance and Author".to_owned(),
        },
        Filter::Select {
            name: "Sort By".to_owned(),
            values: sort_values,
            default: i32::try_from(sort_by_state).unwrap_or(0),
        },
        Filter::Header {
            name: "Order By only works with Popular and Latest".to_owned(),
        },
        Filter::Select {
            name: "Order By".to_owned(),
            values: labels(SORT_ORDERS),
            default: 0,
        },
        Filter::Header {
            name: "Type filters apply based on selected Sort By option".to_owned(),
        },
        Filter::Select {
            name: "Popular Type".to_owned(),
            values: labels(POPULAR_TYPES),
            default: 0,
        },
        Filter::Select {
            name: "Latest Type".to_owned(),
            values: labels(LATEST_TYPES),
            default: 0,
        },
        Filter::Select {
            name: "Search Type".to_owned(),
            values: labels(SEARCH_TYPES),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Filters below ignore text search and all options above".to_owned(),
        },
        Filter::Header {
            name: "Query must match title's non-special characters".to_owned(),
        },
        Filter::Header {
            name: "Separate queries with comma (,)".to_owned(),
        },
    ];
    filters.extend(TEXT_FILTERS.iter().map(|(name, _)| Filter::Text {
        name: (*name).to_owned(),
        default: String::new(),
    }));
    filters
}

fn state_at(changes: &[FilterChange], position: i32, count: usize) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < count)
        .unwrap_or(0)
}

#[must_use]
pub fn sort_by_state(changes: &[FilterChange]) -> usize {
    state_at(changes, 1, SORT_BY.len())
}

#[must_use]
pub fn sort_order(changes: &[FilterChange]) -> &'static str {
    SORT_ORDERS[state_at(changes, 3, SORT_ORDERS.len())].1
}

#[must_use]
pub fn popular_type(changes: &[FilterChange]) -> &'static str {
    POPULAR_TYPES[state_at(changes, 5, POPULAR_TYPES.len())].1
}

#[must_use]
pub fn latest_type(changes: &[FilterChange]) -> &'static str {
    LATEST_TYPES[state_at(changes, 6, LATEST_TYPES.len())].1
}

#[must_use]
pub fn search_type(changes: &[FilterChange]) -> &'static str {
    SEARCH_TYPES[state_at(changes, 7, SEARCH_TYPES.len())].1
}

#[must_use]
pub fn text_searches(changes: &[FilterChange]) -> Vec<(&'static str, Vec<String>)> {
    let mut out = Vec::new();
    for (index, (_, uri)) in TEXT_FILTERS.iter().enumerate() {
        let Ok(offset) = i32::try_from(index) else {
            continue;
        };
        let Some(text) = changes
            .iter()
            .find(|change| change.position == TEXT_FILTER_OFFSET + offset)
            .and_then(|change| change.text_state.as_deref())
        else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        out.push((*uri, state_uris(text)));
    }
    out
}

#[must_use]
pub fn state_uris(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split(',').filter(|part| !part.is_empty()) {
        let cleaned: String = part
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
            .collect();
        let joined = cleaned.split_whitespace().collect::<Vec<_>>().join("_");
        let uri = joined.to_lowercase();
        if !out.contains(&uri) {
            out.push(uri);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_list_matches_the_original_order() {
        let filters = filter_list(POPULAR_DEFAULT_SORT_BY_STATE);
        assert_eq!(filters.len(), 25);
        match &filters[1] {
            Filter::Select { name, values, .. } => {
                assert_eq!(name, "Sort By");
                assert_eq!(values[0], "[Popular] Total Views");
                assert_eq!(values[6], "[Search] Author");
            }
            other => panic!("unexpected filter {other:?}"),
        }
        match &filters[3] {
            Filter::Select { name, .. } => assert_eq!(name, "Order By"),
            other => panic!("unexpected filter {other:?}"),
        }
        match &filters[12] {
            Filter::Text { name, .. } => assert_eq!(name, "Comic Tags"),
            other => panic!("unexpected filter {other:?}"),
        }
    }

    #[test]
    fn sort_by_defaults_follow_the_state() {
        let latest = filter_list(LATEST_DEFAULT_SORT_BY_STATE);
        match &latest[1] {
            Filter::Select { default, .. } => assert_eq!(*default, 3),
            other => panic!("unexpected filter {other:?}"),
        }
    }

    #[test]
    fn text_queries_become_path_segments() {
        assert_eq!(state_uris("Ben 10,Lo t's"), vec!["ben_10", "lo_t_s"]);
        assert_eq!(state_uris("a,,a"), vec!["a"]);
        assert_eq!(state_uris(""), Vec::<String>::new());
    }

    #[test]
    fn selected_states_drive_the_request_type() {
        let changes = [FilterChange {
            position: 1,
            select_state: Some(4),
            ..FilterChange::default()
        }];
        assert_eq!(SORT_BY[sort_by_state(&changes)].0, LATEST_REQUEST_TYPE);
        assert_eq!(SORT_BY[sort_by_state(&[])].0, POPULAR_REQUEST_TYPE);
    }
}
