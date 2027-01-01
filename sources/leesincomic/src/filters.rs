use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRE_NAME: &str = "Thể loại";
pub(crate) const STATUS_NAME: &str = "Tình trạng";
pub(crate) const SORT_NAME: &str = "Sắp xếp";

pub(crate) const STATUS_VALUES: &[&str] = &["Tất cả", "Đang ra", "Hoàn thành"];
pub(crate) const SORT_VALUES: &[&str] = &[
    "Lượt xem nhiều nhất",
    "Yêu thích nhất",
    "Đánh giá cao nhất",
    "Mới cập nhật",
];

pub(crate) const ONGOING_LABEL: &str = "Đang tiến hành";
pub(crate) const COMPLETED_LABELS: &[&str] = &["Hoàn thành", "Đã hoàn thành"];

pub(crate) fn genre_filter(genres: &[String]) -> Filter {
    let mut values = vec!["Tất cả".to_owned()];
    values.extend(genres.iter().cloned());
    Filter::Select {
        name: GENRE_NAME.to_owned(),
        values,
        default: 0,
    }
}

pub(crate) fn status_filter() -> Filter {
    Filter::Select {
        name: STATUS_NAME.to_owned(),
        values: STATUS_VALUES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn sort_filter() -> Filter {
    Filter::Select {
        name: SORT_NAME.to_owned(),
        values: SORT_VALUES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn select_state(changes: &[FilterChange], position: usize) -> usize {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn is_ongoing(status: Option<&str>) -> bool {
    status.is_some_and(|status| status.eq_ignore_ascii_case(ONGOING_LABEL))
}

pub(crate) fn is_completed(status: Option<&str>) -> bool {
    status.is_some_and(|status| {
        COMPLETED_LABELS
            .iter()
            .any(|label| status.eq_ignore_ascii_case(label))
    })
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
    fn statuses_match_the_original_labels() {
        assert!(is_ongoing(Some("Đang tiến hành")));
        assert!(is_completed(Some("Hoàn thành")));
        assert!(is_completed(Some("Đã hoàn thành")));
        assert!(!is_ongoing(Some("Hoàn thành")));
        assert!(!is_completed(None));
    }

    #[test]
    fn select_states_default_to_the_first_option() {
        assert_eq!(select_state(&[], 0), 0);
        assert_eq!(select_state(&[select(2, 3)], 2), 3);
        assert_eq!(select_state(&[select(2, 3)], 0), 0);
    }

    #[test]
    fn the_genre_filter_prepends_all_genres() {
        let genres = vec!["15".to_owned(), "Action".to_owned()];
        match genre_filter(&genres) {
            Filter::Select {
                values, default, ..
            } => {
                assert_eq!(values, vec!["Tất cả", "15", "Action"]);
                assert_eq!(default, 0);
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("expected a select filter"),
        }
    }
}
