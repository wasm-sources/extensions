use ext_common::api::{Filter, FilterChange, TriState};

const SORTS: &[(&str, &str)] = &[
    ("Most bookmarked", "popular"),
    ("Recently updated", "updated"),
    ("Most viewed", "views"),
    ("Longest", "longest"),
    ("Trending", "trending"),
    ("Top rated", "rating"),
    ("Newest", "newest"),
];

const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Dropped", "dropped"),
];

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender-bender"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Josei", "josei"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Mystery", "mystery"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Tragedy", "tragedy"),
    ("Yaoi", "yaoi"),
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::TriState {
                    name: (*label).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        check_group("Type", TYPES),
        check_group("Status", STATUSES),
    ]
}

fn check_group(name: &str, options: &[(&str, &str)]) -> Filter {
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

#[derive(Default)]
pub(crate) struct FilterState {
    sort: usize,
    genres: Vec<TriState>,
    types: Vec<bool>,
    statuses: Vec<bool>,
}

impl FilterState {
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: 0,
            genres: vec![TriState::Ignore; GENRES.len()],
            types: vec![false; TYPES.len()],
            statuses: vec![false; STATUSES.len()],
        };
        for change in changes {
            match change.position {
                0 => {
                    if let Some(sort) = change
                        .select_state
                        .and_then(|sort| usize::try_from(sort).ok())
                    {
                        state.sort = sort;
                    }
                }
                1 => {
                    if let Some(inner) = change.group_change.as_deref() {
                        apply_tri_group(&mut state.genres, inner);
                    }
                }
                2 => {
                    if let Some(inner) = change.group_change.as_deref() {
                        apply_bool_group(&mut state.types, inner);
                    }
                }
                3 => {
                    if let Some(inner) = change.group_change.as_deref() {
                        apply_bool_group(&mut state.statuses, inner);
                    }
                }
                _ => {}
            }
        }
        state
    }

    pub(crate) fn query_pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = Vec::new();
        if let Some((_, sort)) = SORTS.get(self.sort) {
            pairs.push(("sort", (*sort).to_owned()));
        }
        let included = slugs(GENRES, &self.genres, TriState::Include);
        if !included.is_empty() {
            pairs.push(("genre", included.join(",")));
        }
        let excluded = slugs(GENRES, &self.genres, TriState::Exclude);
        if !excluded.is_empty() {
            pairs.push(("exgenre", excluded.join(",")));
        }
        let types = checked(TYPES, &self.types);
        if !types.is_empty() {
            pairs.push(("type", types.join(",")));
        }
        let statuses = checked(STATUSES, &self.statuses);
        if !statuses.is_empty() {
            pairs.push(("status", statuses.join(",")));
        }
        pairs
    }
}

fn slugs(options: &[(&str, &str)], states: &[TriState], wanted: TriState) -> Vec<String> {
    options
        .iter()
        .zip(states)
        .filter(|(_, state)| **state == wanted)
        .map(|((_, slug), _)| (*slug).to_owned())
        .collect()
}

fn checked(options: &[(&str, &str)], states: &[bool]) -> Vec<String> {
    options
        .iter()
        .zip(states)
        .filter(|(_, state)| **state)
        .map(|((_, slug), _)| (*slug).to_owned())
        .collect()
}

fn apply_bool_group(target: &mut [bool], inner: &FilterChange) {
    if let Some(value) = inner.check_box_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn apply_tri_group(target: &mut [TriState], inner: &FilterChange) {
    if let Some(value) = inner.tri_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_state_only_sorts() {
        assert_eq!(
            FilterState::from_changes(&[]).query_pairs(),
            vec![("sort", "popular".to_owned())]
        );
    }

    #[test]
    fn genre_and_checkbox_groups_add_comma_separated_slugs() {
        let changes = [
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
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            FilterState::from_changes(&changes).query_pairs(),
            vec![
                ("sort", "popular".to_owned()),
                ("genre", "action".to_owned()),
                ("type", "manhua".to_owned()),
            ]
        );
    }
}
