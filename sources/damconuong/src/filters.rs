use ext_common::api::{Filter, FilterChange, TriState};

const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Mới cập nhật", "-updated_at"),
    ("Mới nhất", "-created_at"),
    ("Top tuần", "-views_week"),
    ("Đánh giá cao nhất", "-average_rating"),
    ("Cũ nhất", "created_at"),
    ("Xem nhiều", "-views"),
    ("Top ngày", "-views_day"),
    ("Nhiều lượt đánh giá nhất", "-total_ratings"),
    ("Tên A-Z", "name"),
    ("Tên Z-A", "-name"),
];

pub(crate) const STATUSES: &[(&str, &str)] =
    &[("Tất cả", ""), ("Hoàn thành", "1"), ("Đang tiến hành", "2")];

pub(crate) const SEARCH_TYPES: &[(&str, &str)] = &[
    ("Tên truyện", "name"),
    ("Tác giả", "author"),
    ("Họa sĩ", "artist"),
];

pub(crate) const MIN_RATINGS: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("1+ ★", "1"),
    ("2+ ★", "2"),
    ("3+ ★", "3"),
    ("4+ ★", "4"),
    ("5+ ★", "5"),
];

pub(crate) const AI_TRANSLATION: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Chỉ truyện AI dịch", "1"),
    ("Ẩn truyện AI dịch", "0"),
];

#[derive(Clone, Debug)]
pub(crate) struct GenreOption {
    pub(crate) id: i32,
    pub(crate) name: String,
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: options.iter().map(|(label, _)| (*label).into()).collect(),
        default: 0,
    }
}

pub(crate) fn list(genres: Option<&[GenreOption]>) -> Vec<Filter> {
    let mut filters = vec![
        select_filter("Sắp xếp", SORTS),
        select_filter("Tình trạng", STATUSES),
        select_filter("Tìm theo", SEARCH_TYPES),
        select_filter("Đánh giá tối thiểu", MIN_RATINGS),
        select_filter("Bản dịch", AI_TRANSLATION),
    ];
    match genres {
        None => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_FETCH_HINT.into(),
            });
        }
        Some(genres) if !genres.is_empty() => {
            filters.push(Filter::Group {
                name: "Thể loại".into(),
                filters: genres
                    .iter()
                    .map(|genre| Filter::TriState {
                        name: genre.name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
        }
        Some(_) => {}
    }
    filters
}

fn select_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn selected_sort(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 0);
    SORTS.get(idx).map_or("-updated_at", |(_, value)| *value)
}

pub(crate) fn selected_status(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 1);
    STATUSES.get(idx).map_or("", |(_, value)| *value)
}

pub(crate) fn selected_search_type(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 2);
    SEARCH_TYPES.get(idx).map_or("name", |(_, value)| *value)
}

pub(crate) fn selected_min_rating(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 3);
    MIN_RATINGS.get(idx).map_or("", |(_, value)| *value)
}

pub(crate) fn selected_ai_translation(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 4);
    AI_TRANSLATION.get(idx).map_or("", |(_, value)| *value)
}

pub(crate) fn selected_genres(
    changes: &[FilterChange],
    genres: &[GenreOption],
    wanted: TriState,
) -> String {
    let mut states = vec![TriState::Ignore; genres.len()];
    for change in changes.iter().filter(|change| change.position == 5) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(tri_state) = inner.tri_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = tri_state;
        }
    }
    genres
        .iter()
        .zip(states)
        .filter(|(_, state)| *state == wanted)
        .map(|(genre, _)| genre.id.to_string())
        .collect::<Vec<_>>()
        .join(",")
}
