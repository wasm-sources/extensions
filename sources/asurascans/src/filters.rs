use ext_common::api::{Filter, SortSelection};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Latest Update", "latest"),
    ("Popular", "popular"),
    ("Rating", "rating"),
    ("A-Z", "title"),
    ("Newest", "update"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Dropped", "dropped"),
    ("Axed", "axed"),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Mangatoon", "manga"),
];

fn select(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sort By".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        select("Status", STATUSES),
        select("Type", TYPES),
        Filter::Text {
            name: "Min Chapters".to_owned(),
            default: String::new(),
        },
    ]
}

#[must_use]
pub(crate) fn value_at(values: &[(&'static str, &'static str)], index: usize) -> &'static str {
    values.get(index).map_or("", |(_, value)| *value)
}

#[must_use]
pub(crate) fn sort_label_index(value: &str) -> usize {
    SORTS
        .iter()
        .position(|(_, candidate)| *candidate == value)
        .unwrap_or(0)
}
