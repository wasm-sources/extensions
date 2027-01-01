use ext_common::api::{Filter, FilterChange, TriState};

use crate::dto::GenreDto;

const SORT_POSITION: i32 = 0;
const STATUS_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 2;
const SORT_DEFAULT: usize = 2;
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[
    ("Mới cập nhật", "updatedAt"),
    ("Cũ nhất", "oldest"),
    ("Đọc nhiều", "viewNumber"),
    ("Đánh giá cao", "likeNumber"),
    ("Đã hoàn thành", "completed"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Đang tiến hành", "ongoing"),
    ("Đã hoàn thành", "completed"),
    ("Oneshot", "oneshot"),
];

#[must_use]
pub(crate) fn filter_list(genres: Option<&[GenreDto]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Sắp xếp theo".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: i32::try_from(SORT_DEFAULT).unwrap_or(0),
        },
        Filter::Select {
            name: "Tình trạng".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ];
    match genres {
        None => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
            });
        }
        Some(genres) if !genres.is_empty() => filters.push(Filter::Group {
            name: "Thể loại".to_owned(),
            filters: genres
                .iter()
                .map(|genre| Filter::TriState {
                    name: genre.name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        }),
        Some(_) => {}
    }
    filters
}

#[must_use]
pub(crate) fn sort_value(changes: &[FilterChange]) -> &'static str {
    let state = select_state(changes, SORT_POSITION).unwrap_or(SORT_DEFAULT);
    SORTS.get(state).map_or("", |(_, value)| value)
}

#[must_use]
pub(crate) fn status_value(changes: &[FilterChange]) -> &'static str {
    let state = select_state(changes, STATUS_POSITION).unwrap_or(0);
    STATUSES.get(state).map_or("", |(_, value)| value)
}

#[must_use]
pub(crate) fn genre_slugs(
    changes: &[FilterChange],
    genres: &[GenreDto],
    wanted: TriState,
) -> Vec<String> {
    let mut states = vec![TriState::Ignore; genres.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
    {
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
        .map(|(genre, _)| genre.slug.clone())
        .collect()
}

fn select_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}
