use ext_common::api::{Filter, FilterChange};

use crate::dto::{FilterData, FilterOption};

const HEADER: &str = "Bộ lọc bị bỏ qua khi nhập từ khóa tìm kiếm";
const ALL: &str = "Tất cả";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    Classification,
    Genre,
    Doujinshi,
    Author,
}

#[must_use]
pub(crate) fn groups(data: &FilterData) -> Vec<(Group, &Vec<FilterOption>)> {
    let mut groups = Vec::new();
    for (group, options) in [
        (Group::Classification, &data.classifications),
        (Group::Genre, &data.genres),
        (Group::Doujinshi, &data.doujinshi),
        (Group::Author, &data.authors),
    ] {
        if !options.is_empty() {
            groups.push((group, options));
        }
    }
    groups
}

fn select(name: &str, options: &[FilterOption]) -> Filter {
    let mut values = vec![ALL.to_owned()];
    values.extend(options.iter().map(|option| option.name.clone()));
    Filter::Select {
        name: name.to_owned(),
        values,
        default: 0,
    }
}

#[must_use]
pub(crate) fn build_filters(data: &FilterData) -> Vec<Filter> {
    let mut filters = vec![Filter::Header {
        name: HEADER.to_owned(),
    }];
    for (group, options) in groups(data) {
        let name = match group {
            Group::Classification => "Phân loại",
            Group::Genre => "Thể loại",
            Group::Doujinshi => "Doujinshi",
            Group::Author => "Tác giả",
        };
        filters.push(select(name, options));
    }
    filters
}

#[must_use]
pub(crate) fn selected_path(data: &FilterData, changes: &[FilterChange]) -> Option<String> {
    for (index, (_, options)) in groups(data).into_iter().enumerate() {
        let position = i32::try_from(index).unwrap_or(i32::MAX) + 1;
        let Some(change) = changes.iter().find(|change| change.position == position) else {
            continue;
        };
        let state = change
            .select_state
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let Some(option) = state.checked_sub(1).and_then(|index| options.get(index)) else {
            continue;
        };
        if !option.path.is_empty() {
            return Some(option.path.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> FilterData {
        FilterData {
            classifications: vec![FilterOption {
                name: "Hot".to_owned(),
                path: "/truyen-tranh-hot".to_owned(),
            }],
            genres: vec![
                FilterOption {
                    name: "Adult".to_owned(),
                    path: "/genre/adult".to_owned(),
                },
                FilterOption {
                    name: "Fantasy".to_owned(),
                    path: "/genre/fantasy".to_owned(),
                },
            ],
            doujinshi: Vec::new(),
            authors: vec![FilterOption {
                name: "Unknown".to_owned(),
                path: "/artist/unknown".to_owned(),
            }],
        }
    }

    #[test]
    fn filters_skip_empty_groups_and_keep_the_all_option() {
        let filters = build_filters(&data());
        assert_eq!(filters.len(), 4);
        match filters.get(2).unwrap() {
            Filter::Select { name, values, .. } => {
                assert_eq!(name, "Thể loại");
                assert_eq!(
                    values,
                    &vec![ALL.to_owned(), "Adult".to_owned(), "Fantasy".to_owned()]
                );
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("expected a select"),
        }
    }

    #[test]
    fn the_first_selected_group_wins() {
        let change = |position: i32, state: i32| FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(
            selected_path(&data(), &[change(1, 0), change(2, 2)]).as_deref(),
            Some("/genre/fantasy")
        );
        assert_eq!(selected_path(&data(), &[change(1, 0), change(2, 0)]), None);
    }
}
