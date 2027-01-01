use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: [(&str, &str); 5] = [
    ("Relevance", "relevance"),
    ("Recently Added", "newest"),
    ("Oldest", "oldest"),
    ("Popular", "like_vote"),
    ("Explicitness", "erotic_rating"),
];

pub(crate) const STATUSES: [(&str, &str); 4] = [
    ("All", ""),
    ("All Ages", "is_mature:0"),
    ("Mature (18+)", "is_mature:1"),
    ("Uncensored", "is_uncensored:1"),
];

pub(crate) const SORT_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;

pub(crate) fn filter_list() -> Vec<Filter> {
    [("Sort by", &SORTS[..]), ("Content Rating", &STATUSES[..])]
        .into_iter()
        .map(|(name, values)| Filter::Select {
            name: name.to_owned(),
            values: values
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        })
        .collect()
}

pub(crate) fn select_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

pub(crate) fn sort_value(changes: &[FilterChange]) -> &'static str {
    select_state(changes, SORT_POSITION)
        .and_then(|index| SORTS.get(index))
        .map_or(SORTS[0].1, |(_, value)| *value)
}

pub(crate) fn status_value(changes: &[FilterChange]) -> &'static str {
    select_state(changes, STATUS_POSITION)
        .and_then(|index| STATUSES.get(index))
        .map_or(STATUSES[0].1, |(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn sorts_and_statuses_fall_back_to_the_first_entry() {
        assert_eq!(sort_value(&[]), "relevance");
        assert_eq!(sort_value(&[select(SORT_POSITION, 3)]), "like_vote");
        assert_eq!(status_value(&[]), "");
        assert_eq!(status_value(&[select(STATUS_POSITION, 2)]), "is_mature:1");
        assert_eq!(sort_value(&[select(STATUS_POSITION, 2)]), "relevance");
    }

    #[test]
    fn out_of_range_states_are_ignored() {
        assert_eq!(sort_value(&[select(SORT_POSITION, 42)]), "relevance");
        assert_eq!(status_value(&[select(STATUS_POSITION, -1)]), "");
    }
}
