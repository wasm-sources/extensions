use std::fmt::Write;

use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::dto::Term;

const SORTS: [(&str, &str); 5] = [
    ("Popular", "popular"),
    ("Rating", "rating"),
    ("Updated", "updated"),
    ("Bookmarked", "bookmarked"),
    ("Title", "title"),
];
const TYPES: [(&str, &str); 3] = [
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];
const STATUSES: [(&str, &str); 5] = [
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Cancelled", "cancelled"),
    ("On Hiatus", "on-hiatus"),
    ("Unknown", "unknown"),
];
const MODES: [&str; 2] = ["OR", "AND"];
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const POSITION_TYPE: i32 = 1;
pub(crate) const POSITION_STATUS: i32 = 2;
pub(crate) const POSITION_PROJECT: i32 = 3;
pub(crate) const POSITION_GENRE: i32 = 4;
pub(crate) const POSITION_INCLUSION: i32 = 5;
pub(crate) const POSITION_EXCLUSION: i32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Query {
    pub sort: &'static str,
    pub ascending: bool,
    pub types: Vec<String>,
    pub statuses: Vec<String>,
    pub project: bool,
    pub genres: Vec<String>,
    pub genre_exclude: Vec<String>,
    pub inclusion: &'static str,
    pub exclusion: &'static str,
    pub text: String,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            sort: SORTS[0].1,
            ascending: false,
            types: Vec::new(),
            statuses: Vec::new(),
            project: false,
            genres: Vec::new(),
            genre_exclude: Vec::new(),
            inclusion: MODES[0],
            exclusion: MODES[0],
            text: String::new(),
        }
    }
}

impl Query {
    #[must_use]
    pub(crate) fn with_sort(index: usize) -> Self {
        Self {
            sort: SORTS.get(index).map_or(SORTS[0].1, |(_, key)| *key),
            ..Self::default()
        }
    }

    #[must_use]
    pub(crate) fn from_changes(changes: &[FilterChange], terms: &[Term]) -> Self {
        let mut query = Self::default();
        if let Some(sort) = changes
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state)
        {
            query.sort = sort_key(sort.index);
            query.ascending = sort.ascending;
        }
        query.types = checked_values(changes, POSITION_TYPE, &TYPES);
        query.statuses = checked_values(changes, POSITION_STATUS, &STATUSES);
        query.project = changes
            .iter()
            .find(|change| change.position == POSITION_PROJECT)
            .and_then(|change| change.check_box_state)
            .unwrap_or(false);
        let (included, excluded) = genre_states(changes, terms);
        query.genres = included;
        query.genre_exclude = excluded;
        query.inclusion = mode(changes, POSITION_INCLUSION);
        query.exclusion = mode(changes, POSITION_EXCLUSION);
        query
    }

    pub(crate) fn form_parts(&self, nonce: &str, page: i32) -> Vec<(&'static str, String)> {
        vec![
            ("nonce", nonce.to_owned()),
            ("inclusion", self.inclusion.to_owned()),
            ("exclusion", self.exclusion.to_owned()),
            ("page", page.to_string()),
            ("genre", json_list(&self.genres)),
            ("genre_exclude", json_list(&self.genre_exclude)),
            ("author", "[]".to_owned()),
            ("artist", "[]".to_owned()),
            ("project", if self.project { "1" } else { "0" }.to_owned()),
            ("type", json_list(&self.types)),
            ("status", json_list(&self.statuses)),
            (
                "order",
                if self.ascending { "asc" } else { "desc" }.to_owned(),
            ),
            ("orderby", self.sort.to_owned()),
            ("query", self.text.clone()),
        ]
    }
}

fn sort_key(index: i32) -> &'static str {
    usize::try_from(index)
        .ok()
        .and_then(|index| SORTS.get(index))
        .map_or(SORTS[0].1, |(_, key)| *key)
}

fn mode(changes: &[FilterChange], position: i32) -> &'static str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| MODES.get(index).copied())
        .unwrap_or(MODES[0])
}

fn json_list(values: &[String]) -> String {
    serde_json::to_string(values).unwrap_or_default()
}

fn group_children(changes: &[FilterChange], position: i32) -> impl Iterator<Item = &FilterChange> {
    changes
        .iter()
        .filter(move |change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
}

fn checked_values(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Vec<String> {
    group_children(changes, position)
        .filter(|child| child.check_box_state == Some(true))
        .filter_map(|child| usize::try_from(child.position).ok())
        .filter_map(|index| options.get(index))
        .map(|(_, value)| (*value).to_owned())
        .collect()
}

fn sorted_terms(terms: &[Term]) -> Vec<&Term> {
    let mut sorted: Vec<&Term> = terms.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    sorted
}

fn genre_states(changes: &[FilterChange], terms: &[Term]) -> (Vec<String>, Vec<String>) {
    let sorted = sorted_terms(terms);
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for child in group_children(changes, POSITION_GENRE) {
        let Some(term) = usize::try_from(child.position)
            .ok()
            .and_then(|index| sorted.get(index))
        else {
            continue;
        };
        match child.tri_state {
            Some(TriState::Include) => included.push(term.slug.clone()),
            Some(TriState::Exclude) => excluded.push(term.slug.clone()),
            _ => {}
        }
    }
    (included, excluded)
}

pub(crate) fn static_filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        checkbox_group("Type", &TYPES),
        checkbox_group("Status", &STATUSES),
        Filter::CheckBox {
            name: "Project Only".to_owned(),
            default: false,
        },
    ]
}

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn filter_list(genres: Option<&[Term]>) -> Vec<Filter> {
    let mut filters = static_filters();
    match genres {
        None => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        Some(terms) => {
            filters.push(Filter::Group {
                name: "Genre".to_owned(),
                filters: sorted_terms(terms)
                    .into_iter()
                    .map(|term| Filter::TriState {
                        name: term.name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
            filters.push(mode_select("Genre Inclusion Mode"));
            filters.push(mode_select("Genre Exclusion Mode"));
        }
    }
    filters
}

fn mode_select(name: &str) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: MODES.iter().map(|mode| (*mode).to_owned()).collect(),
        default: 0,
    }
}

pub(crate) fn multipart(parts: &[(&str, String)]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----kiryuuFormBoundary7MA4YWxkTrZu0gW";
    let mut body = String::new();
    for (name, value) in parts {
        let _formatted = write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _formatted = write!(body, "--{BOUNDARY}--\r\n");
    (
        format!("multipart/form-data; boundary={BOUNDARY}"),
        body.into_bytes(),
    )
}
