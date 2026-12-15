use ext_common::api::{Filter, FilterChange};

pub const SORT_POSITION: i32 = 1;
pub const STATUS_POSITION: i32 = 2;

pub const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Update time", "updated_desc"),
    ("Views", "views_desc"),
    ("Bookmarks", "bookmark_desc"),
    ("Number of chapters", "chapter_desc"),
];

pub const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];

pub fn build() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filters are ignored when searching by name.".to_owned(),
        },
        select("Order by", SORT_OPTIONS),
        select("Status", STATUS_OPTIONS),
    ]
}

pub fn selected_part(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &'static str)],
) -> &'static str {
    let state = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options.get(state).map_or("", |(_, part)| *part)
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
