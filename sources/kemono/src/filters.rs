use std::collections::HashSet;

use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

pub(crate) const SORTS: &[(&str, &str); 6] = &[
    ("Popularity", "pop"),
    ("Date Indexed", "new"),
    ("Date Updated", "lat"),
    ("Alphabetical Order", "tit"),
    ("Service", "serv"),
    ("Date Favorited", "fav"),
];

const SEARCH_MODES: &[&str] = &["Creators", "Posts"];

#[must_use]
pub(crate) fn default_filter_list(types: &[String]) -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Search Mode".to_owned(),
            values: SEARCH_MODES.iter().map(|s| (*s).to_owned()).collect(),
            default: 0,
        },
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Group {
            name: "Types".to_owned(),
            filters: types
                .iter()
                .map(|name| Filter::TriState {
                    name: name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        Filter::Group {
            name: "Favorites".to_owned(),
            filters: vec![Filter::TriState {
                name: "Favorites Only".to_owned(),
                default: TriState::Ignore,
            }],
        },
    ]
}

#[derive(Clone, Debug)]
pub(crate) struct ParsedFilters {
    pub is_posts_mode: bool,
    pub sort_key: &'static str,
    pub sort_asc: bool,
    pub type_included: HashSet<String>,
    pub type_excluded: HashSet<String>,
    pub fav: Option<bool>,
}

impl ParsedFilters {
    #[must_use]
    pub(crate) fn from_changes(
        types: &[String],
        changes: &[FilterChange],
        default_sort: usize,
    ) -> Self {
        let mut is_posts_mode = false;
        let mut sort_index = default_sort;
        let mut sort_asc = false;
        let mut type_states = vec![TriState::Ignore; types.len()];
        let mut fav_state = TriState::Ignore;

        for change in changes {
            match change.position {
                0 => {
                    if let Some(idx) = change.select_state {
                        is_posts_mode = idx == 1;
                    }
                }
                1 => {
                    if let Some(sort) = change.sort_state {
                        if let Ok(idx) = usize::try_from(sort.index)
                            && idx < SORTS.len()
                        {
                            sort_index = idx;
                        }
                        sort_asc = sort.ascending;
                    }
                }
                2 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Some(tri) = inner.tri_state
                        && let Ok(idx) = usize::try_from(inner.position)
                        && let Some(slot) = type_states.get_mut(idx)
                    {
                        *slot = tri;
                    }
                }
                3 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && inner.position == 0
                        && let Some(tri) = inner.tri_state
                    {
                        fav_state = tri;
                    }
                }
                _ => {}
            }
        }

        let mut type_included = HashSet::new();
        let mut type_excluded = HashSet::new();
        for (name, state) in types.iter().zip(type_states) {
            match state {
                TriState::Include => {
                    type_included.insert(name.to_lowercase());
                }
                TriState::Exclude => {
                    type_excluded.insert(name.to_lowercase());
                }
                TriState::Ignore => {}
            }
        }

        let fav = match fav_state {
            TriState::Include => Some(true),
            TriState::Exclude => Some(false),
            TriState::Ignore => None,
        };

        Self {
            is_posts_mode,
            sort_key: SORTS.get(sort_index).unwrap_or(&SORTS[0]).1,
            sort_asc,
            type_included,
            type_excluded,
            fav,
        }
    }
}
