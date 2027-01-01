use ext_common::api::{Filter, FilterChange};

pub(crate) const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Default", ""),
    ("Latest Update", "latest_update"),
    ("Newest", "newest"),
    ("Title", "title"),
    ("Highest Rated", "rating"),
    ("Most Viewed", "views"),
    ("Trending This Week", "trending-week"),
    ("Trending This Month", "trending-month"),
    ("Trending This Year", "trending-year"),
];

pub(crate) const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("All types", ""),
    ("Manhwa", "Manhwa"),
    ("Manga", "Manga"),
    ("Manhua", "Manhua"),
    ("Webtoons", "Webtoons"),
];

pub(crate) const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All statuses", ""),
    ("Ongoing", "on-going"),
    ("Completed", "end"),
    ("On hold", "on-hold"),
    ("Canceled", "canceled"),
];

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

fn labels(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

#[must_use]
pub(crate) fn filter_list(sort_state: i32) -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: labels(SORT_OPTIONS),
            default: sort_state,
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: labels(TYPE_OPTIONS),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: labels(STATUS_OPTIONS),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn selected<'a>(changes: &[FilterChange], position: i32, options: &'a [(&str, &str)]) -> &'a str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, value)| *value)
}

#[must_use]
pub(crate) fn url_parameters<'a>(
    changes: &'a [FilterChange],
    genres: Option<&'a [(String, String)]>,
) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::new();
    let sort = selected(changes, 0, SORT_OPTIONS);
    if !sort.is_empty() {
        pairs.push(("sort", sort.to_owned()));
    }
    let manga_type = selected(changes, 1, TYPE_OPTIONS);
    if !manga_type.is_empty() {
        pairs.push(("manga_type", manga_type.to_owned()));
    }
    let status = selected(changes, 2, STATUS_OPTIONS);
    if !status.is_empty() {
        pairs.push(("status", status.to_owned()));
    }
    if let Some(genres) = genres {
        let ids: Vec<String> = changes
            .iter()
            .filter(|change| change.position == 3)
            .filter_map(|change| change.group_change.as_deref())
            .filter(|inner| inner.check_box_state == Some(true))
            .filter_map(|inner| usize::try_from(inner.position).ok())
            .filter_map(|index| genres.get(index).map(|(_, id)| id.clone()))
            .collect();
        if !ids.is_empty() {
            pairs.push(("genre", ids.join(",")));
        }
    }
    pairs
}

#[must_use]
pub(crate) fn sort_state(default: &str) -> i32 {
    let index = SORT_OPTIONS
        .iter()
        .position(|(_, value)| *value == default)
        .unwrap_or(0);
    i32::try_from(index).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_list_matches_the_original() {
        let filters = filter_list(0);
        assert_eq!(filters.len(), 5);
        match filters.first().unwrap() {
            Filter::Select { name, values, .. } => {
                assert_eq!(name, "Sort by");
                assert_eq!(*values.first().unwrap(), "Default");
                assert_eq!(*values.get(8).unwrap(), "Trending This Year");
            }
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
        match filters.get(4).unwrap() {
            Filter::Header { name } => assert_eq!(name, FILTER_HINT),
            other @ (Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
    }

    #[test]
    fn sort_defaults_resolve_to_their_state() {
        assert_eq!(sort_state("trending-week"), 6);
        assert_eq!(sort_state("latest_update"), 1);
        assert_eq!(sort_state(""), 0);
        assert_eq!(sort_state("nonsense"), 0);
    }

    #[test]
    fn parameters_follow_the_selected_filters() {
        let changes = [
            FilterChange {
                position: 0,
                select_state: Some(5),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            url_parameters(&changes, None),
            vec![
                ("sort", "views".to_owned()),
                ("status", "on-going".to_owned())
            ]
        );
    }
}
