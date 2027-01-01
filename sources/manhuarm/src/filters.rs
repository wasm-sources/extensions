use ext_common::api::{Filter, FilterChange, TriState};

use crate::data::{GENRES, MTL_GENRES, MTL_SORTS, MTL_STATUSES, SORTS, STATUSES, TYPES};
use crate::sites::Quirk;

pub(crate) struct FilterSet {
    sorts: &'static [(&'static str, &'static str)],
    genres: &'static [(&'static str, &'static str)],
    statuses: &'static [(&'static str, &'static str)],
}

impl FilterSet {
    #[must_use]
    pub(crate) fn for_quirks(quirks: &[Quirk]) -> Self {
        if quirks.contains(&Quirk::MangaMtlArchive) {
            Self {
                sorts: MTL_SORTS,
                genres: MTL_GENRES,
                statuses: MTL_STATUSES,
            }
        } else {
            Self {
                sorts: SORTS,
                genres: GENRES,
                statuses: STATUSES,
            }
        }
    }

    #[must_use]
    pub(crate) fn filters(&self) -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: self
                    .sorts
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: self
                    .genres
                    .iter()
                    .map(|(label, _)| Filter::TriState {
                        name: (*label).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
            checkbox_group("Status", self.statuses),
            checkbox_group("Type", TYPES),
        ]
    }

    #[must_use]
    pub(crate) fn url_params(&self, changes: &[FilterChange]) -> Vec<(&'static str, String)> {
        let mut params = vec![("sort", self.sort_value(changes).to_owned())];
        let genres = tri_states(changes, 1, self.genres.len());
        for (index, state) in genres.into_iter().enumerate() {
            let Some((_, slug)) = self.genres.get(index) else {
                continue;
            };
            match state {
                TriState::Include => params.push(("genre[]", (*slug).to_owned())),
                TriState::Exclude => params.push(("exclude_genre[]", (*slug).to_owned())),
                TriState::Ignore => {}
            }
        }
        push_checked(
            &mut params,
            "status[]",
            self.statuses,
            &checked_states(changes, 2, self.statuses.len()),
        );
        push_checked(
            &mut params,
            "type[]",
            TYPES,
            &checked_states(changes, 3, TYPES.len()),
        );
        params
    }

    fn sort_value(&self, changes: &[FilterChange]) -> &'static str {
        let index = changes
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        self.sorts.get(index).map_or("", |(_, value)| value)
    }
}

fn push_checked(
    params: &mut Vec<(&'static str, String)>,
    key: &'static str,
    options: &[(&str, &str)],
    checked: &[bool],
) {
    for (index, value) in checked.iter().enumerate() {
        if let (true, Some((_, slug))) = (*value, options.get(index)) {
            params.push((key, (*slug).to_owned()));
        }
    }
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

fn group_children(changes: &[FilterChange], position: i32) -> impl Iterator<Item = &FilterChange> {
    changes
        .iter()
        .filter(move |change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
}

fn tri_states(changes: &[FilterChange], position: i32, len: usize) -> Vec<TriState> {
    let mut states = vec![TriState::Ignore; len];
    for child in group_children(changes, position) {
        let index = usize::try_from(child.position).ok();
        if let (Some(index), Some(value)) = (index, child.tri_state)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = value;
        }
    }
    states
}

fn checked_states(changes: &[FilterChange], position: i32, len: usize) -> Vec<bool> {
    let mut states = vec![false; len];
    for child in group_children(changes, position) {
        let index = usize::try_from(child.position).ok();
        if let (Some(index), Some(value)) = (index, child.check_box_state)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = value;
        }
    }
    states
}
