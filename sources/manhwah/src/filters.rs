use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str); 5] = &[
    ("Most Popular", "popular"),
    ("Latest Updates", "latest"),
    ("Recently Added", "new"),
    ("Highest Rating", "rating"),
    ("A - Z (Alphabetical)", "az"),
];

pub(crate) const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        },
    ]
}

pub(crate) fn sort_value(changes: &[FilterChange]) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok());
    index
        .and_then(|index| SORTS.get(index))
        .map_or_else(|| SORTS[0].1.to_owned(), |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sort_selection() {
        let change = |index: i32| FilterChange {
            position: 0,
            select_state: Some(index),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[change(1)]), "latest");
        assert_eq!(sort_value(&[change(4)]), "az");
        assert_eq!(sort_value(&[change(9)]), "popular");
        assert_eq!(sort_value(&[]), "popular");
    }
}
