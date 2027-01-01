use ext_common::api::{Filter, FilterChange, TriState};

const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const SORT_OPTIONS: &[(&str, &str); 4] = &[
    ("Latest update", "newest"),
    ("Popular", "popular"),
    ("A - Z", "title"),
    ("Most chapters", "chapters"),
];

pub(crate) const DEFAULT_SORT_INDEX: usize = 1;

const AVAILABILITY_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("On sale", Some("on_sale")),
    ("Full price", Some("full_price")),
];

const TEXT_QUERY_FILTERS: &[(&str, &str)] = &[
    ("Minimum chapters", "min_chapters"),
    ("Maximum chapters", "max_chapters"),
    ("Added after (YYYY-MM-DD)", "created_after"),
    ("Added before (YYYY-MM-DD)", "created_before"),
];

pub(crate) struct SearchParams {
    pub sort: &'static str,
    pub included_genres: Vec<String>,
    pub excluded_genres: Vec<String>,
    pub availability: Option<&'static str>,
    pub text_queries: Vec<(&'static str, String)>,
}

impl SearchParams {
    #[must_use]
    pub(crate) fn with_sort(sort: &'static str) -> Self {
        Self {
            sort,
            included_genres: Vec::new(),
            excluded_genres: Vec::new(),
            availability: None,
            text_queries: Vec::new(),
        }
    }
}

#[must_use]
pub(crate) fn build_filter_list(genres: Option<&[String]>) -> Vec<Filter> {
    let mut list = vec![Filter::Select {
        name: "Sort by".to_owned(),
        values: SORT_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(DEFAULT_SORT_INDEX).unwrap_or(0),
    }];
    if let Some(genres) = genres {
        list.push(Filter::Group {
            name: "Genres".to_owned(),
            filters: genres
                .iter()
                .map(|name| Filter::TriState {
                    name: name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    list.push(Filter::Select {
        name: "Availability".to_owned(),
        values: AVAILABILITY_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });
    for (name, _) in TEXT_QUERY_FILTERS {
        list.push(Filter::Text {
            name: (*name).to_owned(),
            default: String::new(),
        });
    }
    if genres.is_none() {
        list.push(Filter::Separator {
            name: String::new(),
        });
        list.push(Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        });
    }
    list
}

#[must_use]
pub(crate) fn parse_filter_changes(
    changes: &[FilterChange],
    genres: Option<&[String]>,
) -> SearchParams {
    let mut sort = SORT_OPTIONS[DEFAULT_SORT_INDEX].1;
    let mut availability = None;
    let mut genre_states = genres.map(|g| vec![TriState::Ignore; g.len()]);
    let mut text_values = vec![String::new(); TEXT_QUERY_FILTERS.len()];
    let shift = i32::from(genres.is_some());

    for change in changes {
        if change.position == 0 {
            if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                && let Some((_, val)) = SORT_OPTIONS.get(idx)
            {
                sort = val;
            }
        } else if genres.is_some() && change.position == 1 {
            if let Some(states) = genre_states.as_mut()
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(idx) = usize::try_from(inner.position)
                && let Some(slot) = states.get_mut(idx)
                && let Some(tri) = inner.tri_state
            {
                *slot = tri;
            }
        } else if change.position == 1 + shift {
            if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                && let Some((_, val)) = AVAILABILITY_OPTIONS.get(idx)
            {
                availability = *val;
            }
        } else if let Ok(text_idx) = usize::try_from(change.position - (2 + shift))
            && let Some(slot) = text_values.get_mut(text_idx)
            && let Some(text) = &change.text_state
        {
            slot.clone_from(text);
        }
    }

    let mut included_genres = Vec::new();
    let mut excluded_genres = Vec::new();
    if let (Some(names), Some(states)) = (genres, genre_states) {
        for (name, state) in names.iter().zip(states) {
            match state {
                TriState::Include => included_genres.push(name.clone()),
                TriState::Exclude => excluded_genres.push(name.clone()),
                TriState::Ignore => {}
            }
        }
    }

    let text_queries = TEXT_QUERY_FILTERS
        .iter()
        .zip(text_values)
        .filter_map(|((_, param), value)| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| (*param, trimmed.to_owned()))
        })
        .collect();

    SearchParams {
        sort,
        included_genres,
        excluded_genres,
        availability,
        text_queries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncached_filter_list_includes_hint() {
        let filters = build_filter_list(None);
        assert_eq!(filters.len(), 8);
        assert!(matches!(*filters.get(6).unwrap(), Filter::Separator { .. }));
        assert!(
            matches!(filters.get(7).unwrap(), Filter::Header { name } if name == FILTER_FETCH_HINT)
        );
    }

    #[test]
    fn parses_sort_genres_availability_and_text_filters() {
        let genres = vec!["Action".to_owned(), "Drama".to_owned()];
        let changes = vec![
            FilterChange {
                position: 0,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                text_state: Some(" 10 ".to_owned()),
                ..FilterChange::default()
            },
        ];
        let params = parse_filter_changes(&changes, Some(&genres));
        assert_eq!(params.sort, "title");
        assert_eq!(params.included_genres, vec!["Action"]);
        assert_eq!(params.excluded_genres, vec!["Drama"]);
        assert_eq!(params.availability, Some("on_sale"));
        assert_eq!(params.text_queries, vec![("min_chapters", "10".to_owned())]);
    }
}
