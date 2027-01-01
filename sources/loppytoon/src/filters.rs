use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[("Mới nhất", "newest"), ("Xem nhiều nhất", "views")];

pub(crate) const SORT_POSITION: i32 = 0;
pub(crate) const EXCLUDE_ADULT_POSITION: i32 = 1;

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sắp xếp theo".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::CheckBox {
            name: "Loại trừ 19+".to_owned(),
            default: false,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn sort_part(changes: &[FilterChange]) -> &'static str {
    changes
        .iter()
        .filter(|change| change.position == SORT_POSITION)
        .find_map(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| SORTS.get(index))
        .map_or("newest", |(_, value)| *value)
}

#[must_use]
pub(crate) fn exclude_adult(changes: &[FilterChange]) -> bool {
    changes
        .iter()
        .filter(|change| change.position == EXCLUDE_ADULT_POSITION)
        .find_map(|change| change.check_box_state)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sort_and_adult_changes() {
        let changes = vec![
            FilterChange {
                position: SORT_POSITION,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: EXCLUDE_ADULT_POSITION,
                check_box_state: Some(true),
                ..FilterChange::default()
            },
        ];
        assert_eq!(sort_part(&changes), "views");
        assert!(exclude_adult(&changes));
        assert_eq!(sort_part(&[]), "newest");
        assert!(!exclude_adult(&[]));
    }
}
