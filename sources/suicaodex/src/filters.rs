use std::sync::LazyLock;

use ext_common::api::{Filter, FilterChange, SortSelection};
use regex::Regex;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_NAMES: &[&str] = &["Chương mới nhất", "Ngày phát hành", "Tên truyện", "Năm"];

const SORT_VALUES: &[&str; 4] = &["latestChapter", "publishedAt", "title", "year"];

const STATUSES: &[&str] = &[
    "Tất cả",
    "Đang phát hành",
    "Hoàn thành",
    "Tạm ngưng",
    "Đã hủy",
];

const HAS_CHAPTERS: &[&str] = &["Tất cả", "Có chương", "Chưa có chương"];

pub(crate) const SORT_POSITION: usize = 0;
pub(crate) const STATUS_POSITION: usize = 1;
pub(crate) const HAS_CHAPTER_POSITION: usize = 2;
pub(crate) const YEAR_POSITION: usize = 3;
pub(crate) const AUTHOR_POSITION: usize = 4;
pub(crate) const ARTIST_POSITION: usize = 5;

static UUID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .ok()
});
static YEAR_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[0-9]{4}$").ok());

fn select(name: &str, values: &[&str], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.iter().map(|value| (*value).to_owned()).collect(),
        default,
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sắp xếp theo".to_owned(),
            values: SORT_NAMES.iter().map(|name| (*name).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        select("Trạng thái", STATUSES, 0),
        select("Chương", HAS_CHAPTERS, 1),
        Filter::Text {
            name: "Năm phát hành".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Tác giả, cách nhau bởi dấu phẩy)".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Họa sĩ, cách nhau bởi dấu phẩy)".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn change(changes: &[FilterChange], position: usize) -> Option<&FilterChange> {
    changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
}

#[must_use]
pub(crate) fn sort(changes: &[FilterChange]) -> (&'static str, &'static str) {
    let selection = change(changes, SORT_POSITION)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
    let index = usize::try_from(selection.index)
        .ok()
        .and_then(|index| SORT_VALUES.get(index))
        .map_or(SORT_VALUES[0], |value| *value);
    (index, if selection.ascending { "asc" } else { "desc" })
}

#[must_use]
pub(crate) fn status(changes: &[FilterChange]) -> Option<&'static str> {
    let state = change(changes, STATUS_POSITION).and_then(|change| change.select_state);
    match state {
        Some(1) => Some("ongoing"),
        Some(2) => Some("completed"),
        Some(3) => Some("hiatus"),
        Some(4) => Some("cancelled"),
        _ => None,
    }
}

#[must_use]
pub(crate) fn has_chapter(changes: &[FilterChange]) -> &'static str {
    let state = change(changes, HAS_CHAPTER_POSITION)
        .and_then(|change| change.select_state)
        .unwrap_or(1);
    match state {
        1 => "true",
        2 => "false",
        _ => "all",
    }
}

#[must_use]
pub(crate) fn year(changes: &[FilterChange]) -> Option<String> {
    let text = change(changes, YEAR_POSITION)?.text_state.as_deref()?;
    let trimmed = text.trim();
    YEAR_RE
        .as_ref()
        .filter(|regex| regex.is_match(trimmed))
        .map(|_| trimmed.to_owned())
}

#[must_use]
pub(crate) fn uuids(changes: &[FilterChange], position: usize) -> Vec<String> {
    let Some(text) = change(changes, position).and_then(|change| change.text_state.as_deref())
    else {
        return Vec::new();
    };
    let Some(regex) = UUID_RE.as_ref() else {
        return Vec::new();
    };
    text.split([',', ' ', '\n'])
        .map(str::trim)
        .filter(|candidate| regex.is_match(candidate))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sort_change(index: i32, ascending: bool) -> FilterChange {
        FilterChange {
            position: 0,
            sort_state: Some(SortSelection { index, ascending }),
            ..FilterChange::default()
        }
    }

    fn select_change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    fn text_change(position: i32, text: &str) -> FilterChange {
        FilterChange {
            position,
            text_state: Some(text.to_owned()),
            ..FilterChange::default()
        }
    }

    #[test]
    fn the_default_sort_is_the_latest_chapter_descending() {
        assert_eq!(sort(&[]), ("latestChapter", "desc"));
        assert_eq!(sort(&[sort_change(1, false)]), ("publishedAt", "desc"));
        assert_eq!(sort(&[sort_change(2, true)]), ("title", "asc"));
        assert_eq!(sort(&[sort_change(9, false)]), ("latestChapter", "desc"));
    }

    #[test]
    fn status_and_has_chapter_follow_the_selected_state() {
        assert_eq!(status(&[]), None);
        assert_eq!(status(&[select_change(1, 2)]), Some("completed"));
        assert_eq!(status(&[select_change(1, 0)]), None);
        assert_eq!(has_chapter(&[]), "true");
        assert_eq!(has_chapter(&[select_change(2, 2)]), "false");
        assert_eq!(has_chapter(&[select_change(2, 0)]), "all");
    }

    #[test]
    fn years_must_be_exactly_four_digits() {
        assert_eq!(year(&[text_change(3, " 2024 ")]), Some("2024".to_owned()));
        assert_eq!(year(&[text_change(3, "20245")]), None);
        assert_eq!(year(&[text_change(3, "abcd")]), None);
        assert_eq!(year(&[]), None);
    }

    #[test]
    fn only_whole_uuids_are_kept() {
        let text = "01a0de90-39fe-7fc8-b9f5-2ee382d65691, nope 01a0de90";
        assert_eq!(
            uuids(&[text_change(4, text)], AUTHOR_POSITION),
            vec!["01a0de90-39fe-7fc8-b9f5-2ee382d65691".to_owned()]
        );
        assert_eq!(
            uuids(
                &[text_change(5, "01a0de90-39fe-7fc8-b9f5-2ee382d65691\n")],
                ARTIST_POSITION
            )
            .len(),
            1
        );
    }

    #[test]
    fn the_filter_list_matches_the_original_layout() {
        let list = filters();
        assert_eq!(list.len(), 8);
        assert!(
            matches!(list.first().unwrap(), Filter::Sort { default: Some(selection), .. } if selection.index == 0 && !selection.ascending)
        );
        assert!(
            matches!(list.get(2).unwrap(), Filter::Select { name, default, .. } if name == "Chương" && *default == 1)
        );
        assert!(matches!(list.get(7).unwrap(), Filter::Header { name } if name == FILTER_HINT));
    }
}
