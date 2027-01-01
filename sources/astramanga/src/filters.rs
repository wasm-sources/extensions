use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::dto::{GENRES, SORTS, STATUS_LABELS, TAGS, TYPE_LABELS};

pub(crate) fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(_, label)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn tri_state_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Сортировка".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        },
        tri_state_group("Жанры", GENRES),
        tri_state_group("Теги", TAGS),
        select("Тип", TYPE_LABELS),
        select("Статус", STATUS_LABELS),
    ]
}

pub(crate) fn sort_key(changes: &[FilterChange]) -> String {
    let selection = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 1,
            ascending: false,
        });
    let index = usize::try_from(selection.index)
        .ok()
        .filter(|index| *index < SORTS.len())
        .unwrap_or(1);
    let key = SORTS.get(index).map_or("popularity", |(_, key)| *key);
    if selection.ascending {
        key.to_owned()
    } else {
        format!("-{key}")
    }
}

#[derive(Default)]
pub(crate) struct TriStates {
    pub included: Vec<String>,
    pub excluded: Vec<String>,
}

pub(crate) fn tri_states(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> TriStates {
    let mut state = vec![TriState::Ignore; options.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.tri_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = value;
        }
    }
    let mut states = TriStates::default();
    for ((_, id), value) in options.iter().zip(state) {
        match value {
            TriState::Include => states.included.push((*id).to_owned()),
            TriState::Exclude => states.excluded.push((*id).to_owned()),
            TriState::Ignore => {}
        }
    }
    states
}

pub(crate) fn select_id(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Option<String> {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < options.len())
        .unwrap_or(0);
    options
        .get(index)
        .map(|(id, _)| (*id).to_owned())
        .filter(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner(position: i32, value: TriState) -> FilterChange {
        FilterChange {
            group_change: Some(Box::new(FilterChange {
                position,
                tri_state: Some(value),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn prefixes_descending_sorts() {
        let ascending = FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 0,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        assert_eq!(sort_key(&[ascending]), "rating");
        assert_eq!(sort_key(&[]), "-popularity");
    }

    #[test]
    fn splits_included_and_excluded_ids_in_option_order() {
        let changes = [
            FilterChange {
                position: 1,
                ..inner(2, TriState::Include)
            },
            FilterChange {
                position: 1,
                ..inner(0, TriState::Exclude)
            },
        ];
        let states = tri_states(&changes, 1, GENRES);
        assert_eq!(states.included, vec!["3".to_owned()]);
        assert_eq!(states.excluded, vec!["1".to_owned()]);
    }

    #[test]
    fn drops_the_all_option_of_a_select() {
        let all = FilterChange {
            position: 3,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(select_id(&[all], 3, TYPE_LABELS), Some("manga".to_owned()));
        assert_eq!(select_id(&[], 3, TYPE_LABELS), None);
    }
}
