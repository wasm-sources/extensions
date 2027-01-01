use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

pub(crate) const GENRES: [&str; 39] = [
    "Action",
    "18+",
    "Adult",
    "Anime",
    "Comedy",
    "Comic",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Historical",
    "Horror",
    "Josei",
    "Live action",
    "Manhua",
    "Manhwa",
    "Martial Art",
    "Mature",
    "Mecha",
    "Mystery",
    "One shot",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-fi",
    "Seinen",
    "Shoujo",
    "Shojou Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Tragedy",
    "Adventure",
    "Yaoi",
];

const STATUS_VALUES: [&str; 3] = ["", "1", "2"];

pub(crate) struct SearchParams {
    pub author: String,
    pub group: String,
    pub status: &'static str,
    pub sort: &'static str,
    pub ascending: bool,
    pub included_genres: Vec<&'static str>,
    pub excluded_genres: Vec<&'static str>,
}

impl Default for SearchParams {
    fn default() -> Self {
        Self {
            author: String::new(),
            group: String::new(),
            status: "",
            sort: "views",
            ascending: false,
            included_genres: Vec::new(),
            excluded_genres: Vec::new(),
        }
    }
}

#[must_use]
pub(crate) fn build_filters() -> Vec<Filter> {
    let genres = GENRES
        .iter()
        .map(|name| Filter::TriState {
            name: (*name).to_owned(),
            default: TriState::Ignore,
        })
        .collect();
    vec![
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Group".to_owned(),
            default: String::new(),
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: vec![
                "Any".to_owned(),
                "Completed".to_owned(),
                "Ongoing".to_owned(),
            ],
            default: 0,
        },
        Filter::Sort {
            name: "Sorted By".to_owned(),
            values: vec![
                "A-Z".to_owned(),
                "Most vỉews".to_owned(),
                "Last updated".to_owned(),
            ],
            default: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        },
        Filter::Group {
            name: "Genre".to_owned(),
            filters: genres,
        },
    ]
}

#[must_use]
pub(crate) fn parse_filter_changes(changes: &[FilterChange]) -> SearchParams {
    let mut params = SearchParams::default();
    let mut genre_states = [TriState::Ignore; GENRES.len()];
    for change in changes {
        match change.position {
            0 => {
                if let Some(text) = &change.text_state {
                    params.author.clone_from(text);
                }
            }
            1 => {
                if let Some(text) = &change.text_state {
                    params.group.clone_from(text);
                }
            }
            2 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && let Some(val) = STATUS_VALUES.get(idx)
                {
                    params.status = val;
                }
            }
            3 => {
                if let Some(sort) = change.sort_state {
                    params.sort = match sort.index {
                        0 => "name",
                        1 => "views",
                        _ => "last_update",
                    };
                    params.ascending = sort.ascending;
                }
            }
            4 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Ok(pos) = usize::try_from(inner.position)
                    && let Some(slot) = genre_states.get_mut(pos)
                    && let Some(state) = inner.tri_state
                {
                    *slot = state;
                }
            }
            _ => {}
        }
    }
    for (idx, state) in genre_states.iter().enumerate() {
        match state {
            TriState::Include => params
                .included_genres
                .push(*GENRES.get(idx).unwrap_or(&GENRES[0])),
            TriState::Exclude => params
                .excluded_genres
                .push(*GENRES.get(idx).unwrap_or(&GENRES[0])),
            TriState::Ignore => {}
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_and_changed_filters() {
        let defaults = parse_filter_changes(&[]);
        assert_eq!(defaults.status, "");
        assert_eq!(defaults.sort, "views");
        assert!(!defaults.ascending);

        let changes = vec![
            FilterChange {
                position: 0,
                text_state: Some("Oda".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                sort_state: Some(SortSelection {
                    index: 2,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                group_change: Some(Box::new(FilterChange {
                    position: 2,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let parsed = parse_filter_changes(&changes);
        assert_eq!(parsed.author, "Oda");
        assert_eq!(parsed.status, "1");
        assert_eq!(parsed.sort, "last_update");
        assert!(parsed.ascending);
        assert_eq!(parsed.included_genres, vec!["Action"]);
        assert_eq!(parsed.excluded_genres, vec!["Adult"]);
    }
}
