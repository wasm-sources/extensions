use ext_common::api::{Filter, FilterChange};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Đang ra", "ongoing"),
    ("Hoàn thành", "completed"),
];

pub(crate) const ADULTS: &[(&str, &str)] =
    &[("All", ""), ("Bỏ qua 18+", "safe"), ("Chỉ 18+", "only18")];

pub(crate) const SORTS: &[(&str, &str); 4] = &[
    ("Mới cập nhật", "latest"),
    ("Lượt xem nhiều", "views"),
    ("Đánh giá cao", "rating"),
    ("Tên truyện (A → Z)", "az"),
];

pub(crate) const STATUS_POSITION: usize = 0;
pub(crate) const ADULT_POSITION: usize = 1;
pub(crate) const SORT_POSITION: usize = 2;

fn select(name: &str, table: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Status", STATUSES),
        select("Explicit", ADULTS),
        select("Order", SORTS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn selected<'a>(
    changes: &[FilterChange],
    position: usize,
    table: &'a [(&str, &'a str)],
) -> Option<&'a str> {
    changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| table.get(index))
        .map(|(_, value)| *value)
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn the_all_option_is_treated_as_unset() {
        assert_eq!(selected(&[change(0, 0)], STATUS_POSITION, STATUSES), None);
        assert_eq!(
            selected(&[change(0, 1)], STATUS_POSITION, STATUSES),
            Some("ongoing")
        );
        assert_eq!(selected(&[], SORT_POSITION, SORTS), None);
    }

    #[test]
    fn the_default_sort_is_not_in_the_change_list() {
        assert_eq!(
            selected(&[change(2, 0)], SORT_POSITION, SORTS),
            Some("latest")
        );
        assert_eq!(selected(&[change(2, 3)], SORT_POSITION, SORTS), Some("az"));
        assert_eq!(
            selected(&[change(1, 2)], ADULT_POSITION, ADULTS),
            Some("only18")
        );
    }

    #[test]
    fn the_filter_list_without_data_only_has_three_selects() {
        let list = filters();
        assert_eq!(list.len(), 5);
        assert!(matches!(list.first().unwrap(), Filter::Select { name, .. } if name == "Status"));
        assert!(matches!(list.get(4).unwrap(), Filter::Header { name } if name == FILTER_HINT));
    }
}
