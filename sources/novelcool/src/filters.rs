use ext_common::api::{Filter, FilterChange, TriState};

const STATUSES: &[(&str, &str)] = &[("All", ""), ("Completed", "YES"), ("Ongoing", "NO")];

const RATINGS: &[(&str, &str)] = &[
    ("All", ""),
    ("5 Star", "5"),
    ("4 Star", "4"),
    ("3 Star", "3"),
    ("2 Star", "2"),
];

const AUTHOR: i32 = 0;
const STATUS: i32 = 1;
const RATING: i32 = 2;
const GENRE: i32 = 3;

pub(crate) fn unsupported_header() -> Filter {
    Filter::Header {
        name: "Not supported when using App API".to_owned(),
    }
}

pub(crate) fn filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        select("Status", STATUSES),
        select("Rating", RATINGS),
    ];
    if let Some(genres) = genres {
        filters.push(Filter::Group {
            name: "Genres".to_owned(),
            filters: genres
                .iter()
                .map(|(name, _)| Filter::TriState {
                    name: name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    filters
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[derive(Debug, Default)]
pub(crate) struct SearchState {
    pub author: String,
    pub status: String,
    pub rating: String,
    pub included: Vec<String>,
    pub excluded: Vec<String>,
    pub genres_loaded: bool,
}

impl SearchState {
    pub(crate) fn from_changes(changes: &[FilterChange], genres: &[(String, String)]) -> Self {
        let mut author = String::new();
        let mut status = 0;
        let mut rating = 0;
        let mut tri_states = vec![TriState::Ignore; genres.len()];
        for change in changes {
            match change.position {
                AUTHOR => {
                    if let Some(text) = &change.text_state {
                        author.clone_from(text);
                    }
                }
                STATUS => set_index(&mut status, change.select_state),
                RATING => set_index(&mut rating, change.select_state),
                GENRE => set_tri_state(&mut tri_states, change),
                _ => {}
            }
        }
        let mut state = Self {
            author: author.trim().to_owned(),
            status: value_of(STATUSES, status),
            rating: value_of(RATINGS, rating),
            genres_loaded: !genres.is_empty(),
            ..Self::default()
        };
        for ((_, id), tri) in genres.iter().zip(tri_states) {
            match tri {
                TriState::Include => state.included.push(id.clone()),
                TriState::Exclude => state.excluded.push(id.clone()),
                TriState::Ignore => {}
            }
        }
        state
    }
}

fn value_of(options: &[(&str, &str)], index: usize) -> String {
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn set_index(slot: &mut usize, select_state: Option<i32>) {
    if let Some(index) = select_state.and_then(|value| usize::try_from(value).ok()) {
        *slot = index;
    }
}

fn set_tri_state(states: &mut [TriState], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    let Some(state) = inner.tri_state else {
        return;
    };
    if let Some(slot) = usize::try_from(inner.position)
        .ok()
        .and_then(|index| states.get_mut(index))
    {
        *slot = state;
    }
}
