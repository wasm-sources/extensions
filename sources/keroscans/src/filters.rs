use ext_common::api::{Filter, FilterChange};

pub(crate) struct SelectList {
    pub name: &'static str,
    pub id: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

const STATUS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
];

const DEMOGRAPHIC: &[(&str, &str)] = &[
    ("Any", ""),
    ("Josei", "josei"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
];

const FORMAT: &[(&str, &str)] = &[
    ("Any", ""),
    ("Serialized", "Serialized"),
    ("One-Shot", "one_shot"),
];

const RATING: &[(&str, &str)] = &[
    ("Any", ""),
    ("Unrated", "unrated"),
    ("All Ages", "all_ages"),
    ("Teen", "teen"),
    ("Mature", "mature"),
    ("Adult", "adult"),
];

const SORT: &[(&str, &str)] = &[
    ("Latest updated", "latest"),
    ("Recently added", "added"),
    ("Most popular", "popular"),
    ("Title A-Z", "title_asc"),
    ("Title Z-A", "title_desc"),
    ("Release year", "year"),
];

pub(crate) const FILTERS: &[SelectList] = &[
    SelectList {
        name: "Status",
        id: "status",
        values: STATUS,
    },
    SelectList {
        name: "Demographic",
        id: "demographic",
        values: DEMOGRAPHIC,
    },
    SelectList {
        name: "Format",
        id: "format",
        values: FORMAT,
    },
    SelectList {
        name: "Content Rating",
        id: "rating",
        values: RATING,
    },
    SelectList {
        name: "Sort",
        id: "sort",
        values: SORT,
    },
];

pub(crate) fn filter_list() -> Vec<Filter> {
    let mut list: Vec<Filter> = FILTERS
        .iter()
        .map(|filter| Filter::Select {
            name: filter.name.to_owned(),
            values: filter
                .values
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        })
        .collect();
    list.push(Filter::Separator {
        name: String::new(),
    });
    list.push(Filter::Header {
        name: "Tap 'Reset' to load filters".to_owned(),
    });
    list
}

fn state_of(changes: &[FilterChange], position: usize) -> usize {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn query_pairs(changes: &[FilterChange]) -> Vec<(&'static str, &'static str)> {
    FILTERS
        .iter()
        .enumerate()
        .filter_map(|(position, filter)| {
            let value = filter
                .values
                .get(state_of(changes, position))
                .map(|(_, value)| *value)?;
            (!value.is_empty()).then_some((filter.id, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, index: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(index),
            ..FilterChange::default()
        }
    }

    #[test]
    fn defaults_only_add_the_sort_param() {
        assert_eq!(query_pairs(&[]), vec![("sort", "latest")]);
    }

    #[test]
    fn selects_add_params_in_filter_order() {
        assert_eq!(
            query_pairs(&[select(0, 1), select(2, 2), select(4, 2)]),
            vec![
                ("status", "ongoing"),
                ("format", "one_shot"),
                ("sort", "popular"),
            ]
        );
    }

    #[test]
    fn the_filter_list_ends_with_the_fetch_hint() {
        let list = filter_list();
        assert_eq!(list.len(), FILTERS.len() + 2);
        assert!(matches!(
            list.get(FILTERS.len()).unwrap(),
            Filter::Separator { .. }
        ));
        match list.get(FILTERS.len() + 1).unwrap() {
            Filter::Header { name } => assert_eq!(name, "Tap 'Reset' to load filters"),
            Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("expected the fetch hint header"),
        }
    }
}
