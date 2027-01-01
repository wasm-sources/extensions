use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

pub(crate) const SORT_OPTIONS: &[&str] = &["Name", "Most read", "Last updated"];
pub(crate) const STATUS_LABELS: &[&str] = &["Any", "Ongoing", "Completed"];
pub(crate) const STATUS_VALUES: &[&str] = &["", "2", "1"];
pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Demons", "demons"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender-bender"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Magic", "magic"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Mystery", "mystery"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Super Power", "super-power"),
    ("Supernatural", "supernatural"),
    ("Tragedy", "tragedy"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];
pub(crate) const DEFAULT_SORT_INDEX: i32 = 2;

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORT_OPTIONS.iter().map(|name| (*name).to_owned()).collect(),
            default: Some(SortSelection {
                index: DEFAULT_SORT_INDEX,
                ascending: false,
            }),
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::TriState {
                    name: (*name).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Group".to_owned(),
            default: String::new(),
        },
    ]
}

pub(crate) struct SearchState {
    pub sort_index: i32,
    pub ascending: bool,
    pub genres: Vec<TriState>,
    pub status: usize,
    pub author: String,
    pub group: String,
}

impl SearchState {
    #[must_use]
    pub(crate) fn sort_value(&self) -> &'static str {
        match self.sort_index {
            0 => "name",
            1 => "views",
            _ => "last_update",
        }
    }

    #[must_use]
    pub(crate) const fn sort_type(&self) -> &'static str {
        if self.ascending { "ASC" } else { "DESC" }
    }

    fn genres_where(&self, state: TriState) -> Vec<&'static str> {
        self.genres
            .iter()
            .zip(GENRES)
            .filter(|(current, _)| **current == state)
            .map(|(_, (_, slug))| *slug)
            .collect()
    }

    #[must_use]
    pub(crate) fn included_genres(&self) -> Vec<&'static str> {
        self.genres_where(TriState::Include)
    }

    #[must_use]
    pub(crate) fn excluded_genres(&self) -> Vec<&'static str> {
        self.genres_where(TriState::Exclude)
    }
}

#[must_use]
pub(crate) fn search_state(changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState {
        sort_index: DEFAULT_SORT_INDEX,
        ascending: false,
        genres: vec![TriState::Ignore; GENRES.len()],
        status: 0,
        author: String::new(),
        group: String::new(),
    };
    for change in changes {
        match change.position {
            0 => {
                if let Some(sort) = change.sort_state {
                    state.sort_index = sort.index;
                    state.ascending = sort.ascending;
                }
            }
            1 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(slot) = usize::try_from(inner.position)
                        .ok()
                        .and_then(|index| state.genres.get_mut(index))
                    && let Some(tri_state) = inner.tri_state
                {
                    *slot = tri_state;
                }
            }
            2 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    && index < STATUS_VALUES.len()
                {
                    state.status = index;
                }
            }
            3 => {
                if let Some(text) = &change.text_state {
                    state.author.clone_from(text);
                }
            }
            4 => {
                if let Some(text) = &change.text_state {
                    state.group.clone_from(text);
                }
            }
            _ => {}
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_change(position: i32, tri_state: TriState) -> FilterChange {
        FilterChange {
            position: 1,
            group_change: Some(Box::new(FilterChange {
                position,
                tri_state: Some(tri_state),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn defaults_match_the_original() {
        let state = search_state(&[]);
        assert_eq!(state.sort_value(), "last_update");
        assert_eq!(state.sort_type(), "DESC");
        assert_eq!(state.included_genres(), Vec::<&str>::new());
        assert_eq!(state.excluded_genres(), Vec::<&str>::new());
        assert_eq!(*STATUS_VALUES.get(state.status).unwrap(), "");
    }

    #[test]
    fn changes_are_applied_by_position() {
        let state = search_state(&[
            FilterChange {
                position: 0,
                sort_state: Some(SortSelection {
                    index: 1,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
            group_change(0, TriState::Include),
            group_change(1, TriState::Exclude),
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                text_state: Some("Osamu".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                text_state: Some("Group X".to_owned()),
                ..FilterChange::default()
            },
        ]);
        assert_eq!(state.sort_value(), "views");
        assert_eq!(state.sort_type(), "ASC");
        assert_eq!(state.included_genres(), vec!["action"]);
        assert_eq!(state.excluded_genres(), vec!["adult"]);
        assert_eq!(*STATUS_VALUES.get(state.status).unwrap(), "2");
        assert_eq!(state.author, "Osamu");
        assert_eq!(state.group, "Group X");
    }

    #[test]
    fn filter_list_has_the_recorded_shape() {
        let filters = filter_list();
        assert_eq!(filters.len(), 5);
        match filters.get(1).unwrap() {
            Filter::Group { name, filters } => {
                assert_eq!(name, "Genres");
                assert_eq!(filters.len(), GENRES.len());
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. } => panic!("second filter is not a group"),
        }
    }
}
