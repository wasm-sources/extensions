use ext_common::api::{Filter, FilterChange};

pub const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub const STATUSES: [(&str, &str); 5] = [
    ("Tất cả", ""),
    ("Đang cập nhật", "ongoing"),
    ("Hoàn thành", "completed"),
    ("Tạm ngưng", "hiatus"),
    ("Đã hủy", "cancelled"),
];

pub const SORTS: [(&str, &str); 3] = [
    ("Mới nhất", "updated_at"),
    ("A → Z", "title"),
    ("Phổ biến", "popular"),
];

pub fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Trạng thái".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Sắp xếp".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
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

#[derive(Default)]
pub struct SearchFilters {
    pub status: Option<String>,
    pub sort: String,
    pub genres: Vec<String>,
    pub excluded_genres: Vec<String>,
}

pub fn search_filters(changes: &[FilterChange]) -> Result<SearchFilters, String> {
    let mut state = SearchFilters {
        sort: "updated_at".to_owned(),
        ..SearchFilters::default()
    };
    for change in changes {
        match change.position {
            0 => {
                if change.group_change.is_none() {
                    return Err("Expected group change at position 0".to_owned());
                }
            }
            1 => {
                if let Some(selected) = change
                    .select_state
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| STATUSES.get(index))
                    .map(|(_, value)| *value)
                    .filter(|value| !value.is_empty())
                {
                    state.status = Some(selected.to_owned());
                }
            }
            2 => {
                if let Some(selected) = change
                    .select_state
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| SORTS.get(index))
                    .map(|(_, value)| *value)
                {
                    state.sort.clone_from(&selected.to_owned());
                }
            }
            _ => {}
        }
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_select_change_on_the_genre_group() {
        let change = FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(
            search_filters(&[change]).err(),
            Some("Expected group change at position 0".to_owned())
        );
    }

    #[test]
    fn reads_status_and_sort() {
        let changes = [
            FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(2),
                ..FilterChange::default()
            },
        ];
        let state = search_filters(&changes).expect("filters");
        assert_eq!(state.status.as_deref(), Some("completed"));
        assert_eq!(state.sort, "popular");
        assert_eq!(
            search_filters(&[]).map(|s| s.sort).ok().as_deref(),
            Some("updated_at")
        );
    }
}
