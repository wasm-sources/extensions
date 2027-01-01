use ext_common::api::{Filter, FilterChange, TriState};

use crate::dto::FilterOption;

pub(crate) const COUNTRY_VALUES: [(&str, &str); 5] = [
    ("Tất cả", ""),
    ("Nhật Bản", "nhat-ban"),
    ("Trung Quốc", "trung-quoc"),
    ("Hàn Quốc", "han-quoc"),
    ("Việt Nam", "viet-nam"),
];
pub(crate) const STATUS_VALUES: [(&str, &str); 3] = [
    ("Tất cả", ""),
    ("Đang tiến hành", "ongoing"),
    ("Đã hoàn thành", "completed"),
];
pub(crate) const SORT_VALUES: [(&str, &str); 4] = [
    ("Mới cập nhật", "date"),
    ("Xem nhiều nhất", "views"),
    ("Tiêu đề A-Z", "title"),
    ("Yêu thích nhiều nhất", "favorites"),
];
pub(crate) const AGE_VALUES: [(&str, &str); 3] = [
    ("Tất cả", ""),
    ("Không 18+", "non_18"),
    ("18+ (Người lớn)", "is_18"),
];
pub(crate) const CHAPTER_VALUES: [(&str, &str); 5] = [
    ("Tất cả", ""),
    ("Một chương (Oneshot)", "one"),
    ("2 - 10 chương", "two_ten"),
    ("11 - 50 chương", "eleven_fifty"),
    ("Nhiều hơn 50 chương", "fifty_plus"),
];

fn select(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn build_filters(
    categories: Option<&[FilterOption]>,
    genres: Option<&[FilterOption]>,
) -> Vec<Filter> {
    let mut filters = vec![
        select("Quốc gia", &COUNTRY_VALUES),
        select("Trạng thái", &STATUS_VALUES),
        select("Sắp xếp", &SORT_VALUES),
        select("Độ tuổi", &AGE_VALUES),
        select("Số chương", &CHAPTER_VALUES),
    ];
    if let Some(categories) = categories.filter(|items| !items.is_empty()) {
        let mut values = vec!["Tất cả".to_owned()];
        values.extend(categories.iter().map(|option| option.name.clone()));
        filters.push(Filter::Select {
            name: "Danh mục".to_owned(),
            values,
            default: 0,
        });
    }
    if let Some(genres) = genres.filter(|items| !items.is_empty()) {
        filters.push(Filter::Group {
            name: "Thể loại".to_owned(),
            filters: genres
                .iter()
                .map(|option| Filter::TriState {
                    name: option.name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    filters
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub country: usize,
    pub status: usize,
    pub sort: usize,
    pub age: usize,
    pub chapters: usize,
    pub category: Option<usize>,
    pub genres: Vec<TriState>,
}

impl SearchState {
    pub(crate) fn from_changes(changes: &[FilterChange], genre_count: usize) -> Self {
        let mut state = Self {
            genres: vec![TriState::Ignore; genre_count],
            ..Self::default()
        };
        for change in changes {
            match change.position {
                0 => state.country = select_index(change.select_state, COUNTRY_VALUES.len()),
                1 => state.status = select_index(change.select_state, STATUS_VALUES.len()),
                2 => state.sort = select_index(change.select_state, SORT_VALUES.len()),
                3 => state.age = select_index(change.select_state, AGE_VALUES.len()),
                4 => state.chapters = select_index(change.select_state, CHAPTER_VALUES.len()),
                5 => state.category = change.select_state.and_then(|v| usize::try_from(v).ok()),
                6 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Ok(position) = usize::try_from(inner.position)
                        && let Some(slot) = state.genres.get_mut(position)
                        && let Some(tri) = inner.tri_state
                    {
                        *slot = tri;
                    }
                }
                _ => {}
            }
        }
        state
    }

    pub(crate) fn pairs<'a>(
        &'a self,
        category_values: &'a [String],
        genres: &'a [FilterOption],
    ) -> Vec<(&'a str, String)> {
        let mut pairs = Vec::new();
        push_part(
            &mut pairs,
            "country",
            COUNTRY_VALUES
                .get(self.country)
                .unwrap_or(&COUNTRY_VALUES[0]),
        );
        push_part(
            &mut pairs,
            "status",
            STATUS_VALUES.get(self.status).unwrap_or(&STATUS_VALUES[0]),
        );
        push_part(
            &mut pairs,
            "orderby",
            SORT_VALUES.get(self.sort).unwrap_or(&SORT_VALUES[0]),
        );
        push_part(
            &mut pairs,
            "age_rating",
            AGE_VALUES.get(self.age).unwrap_or(&AGE_VALUES[0]),
        );
        push_part(
            &mut pairs,
            "chapters_range",
            CHAPTER_VALUES
                .get(self.chapters)
                .unwrap_or(&CHAPTER_VALUES[0]),
        );
        if let Some(category) = self.category
            && let Some(slug) = category_values.get(category)
            && !slug.is_empty()
        {
            pairs.push(("category", slug.clone()));
        }
        for (index, state) in self.genres.iter().enumerate() {
            let Some(option) = genres.get(index) else {
                continue;
            };
            match state {
                TriState::Include => {
                    pairs.push(("include_genres[]", option.slug.clone()));
                }
                TriState::Exclude => {
                    pairs.push(("exclude_genres[]", option.slug.clone()));
                }
                TriState::Ignore => {}
            }
        }
        pairs
    }
}

fn push_part<'a>(pairs: &mut Vec<(&'a str, String)>, name: &'a str, value: &(&str, &str)) {
    if !value.1.is_empty() {
        pairs.push((name, value.1.to_owned()));
    }
}

fn select_index(state: Option<i32>, len: usize) -> usize {
    state
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < len)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_only_send_the_sort_order() {
        let state = SearchState::default();
        assert_eq!(state.pairs(&[], &[]), vec![("orderby", "date".to_owned())]);
    }

    #[test]
    fn country_comes_before_the_sort_order() {
        let state = SearchState {
            country: 1,
            ..SearchState::default()
        };
        assert_eq!(
            state.pairs(&[], &[]),
            vec![
                ("country", "nhat-ban".to_owned()),
                ("orderby", "date".to_owned())
            ]
        );
    }

    #[test]
    fn genre_tri_state_picks_the_parameter() {
        let options = vec![FilterOption {
            name: "Action".to_owned(),
            slug: "action".to_owned(),
        }];
        let state = SearchState {
            genres: vec![TriState::Exclude],
            ..SearchState::default()
        };
        assert_eq!(
            state.pairs(&[], &options),
            vec![
                ("orderby", "date".to_owned()),
                ("exclude_genres[]", "action".to_owned())
            ]
        );
    }
}
