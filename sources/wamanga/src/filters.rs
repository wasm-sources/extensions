use ext_common::api::{Filter, FilterChange, SortSelection};

const YEAR_MIN: i64 = 1990;
const YEAR_MAX: i64 = 2100;

pub(crate) const SORT_ENTRIES: [(&str, &str); 5] = [
    ("Обновлениям", "updatedAt"),
    ("Лайкам", "likes"),
    ("Новизне", "createdAt"),
    ("Просмотрам", "views"),
    ("Алфавиту", "alphabetical"),
];

pub(crate) const TYPES: [(&str, &str); 5] = [
    ("Манга", "manga"),
    ("Манхва", "manhwa"),
    ("Манхуа", "manhua"),
    ("Комикс", "comic"),
    ("Рукопись", "manuscript"),
];

pub(crate) const STATUSES: [(&str, &str); 7] = [
    ("Онгоинг", "ongoing"),
    ("Завершено", "completed"),
    ("Перерыв", "hiatus"),
    ("Отменено", "cancelled"),
    ("Неизвестно", "unknown"),
    ("Заброшено", "abandoned"),
    ("Анонсировано", "announced"),
];

pub(crate) const TRANSLATION_STATUSES: [(&str, &str); 7] = STATUSES;

pub(crate) const PEGI_RATINGS: [(&str, &str); 5] = [
    ("3+", "3+"),
    ("6+", "6+"),
    ("12+", "12+"),
    ("16+", "16+"),
    ("18+", "18+"),
];

fn check_box_group(name: &str, entries: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: entries
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Сортировать по".to_owned(),
            values: SORT_ENTRIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        check_box_group("Тип тайтла", &TYPES),
        check_box_group("Статус тайтла", &STATUSES),
        check_box_group("Статус перевода", &TRANSLATION_STATUSES),
        check_box_group("Возрастное ограничение", &PEGI_RATINGS),
        Filter::Group {
            name: "Год".to_owned(),
            filters: vec![
                Filter::Text {
                    name: format!("От (Минимум: {YEAR_MIN})"),
                    default: String::new(),
                },
                Filter::Text {
                    name: format!("До (Максимум: {YEAR_MAX})"),
                    default: String::new(),
                },
            ],
        },
    ]
}

#[derive(Clone, Copy)]
pub(crate) struct Sort {
    pub index: usize,
    pub descending: bool,
}

pub(crate) fn sort(changes: &[FilterChange]) -> Sort {
    let selection = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
    let index = usize::try_from(selection.index)
        .ok()
        .filter(|index| *index < SORT_ENTRIES.len())
        .unwrap_or(0);
    Sort {
        index,
        descending: !selection.ascending,
    }
}

pub(crate) fn checked<'a>(
    changes: &[FilterChange],
    position: i32,
    entries: &'a [(&str, &str)],
) -> Vec<&'a str> {
    let mut state = vec![false; entries.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(is_checked) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = is_checked;
        }
    }
    entries
        .iter()
        .zip(state)
        .filter_map(|((_, value), is_checked)| is_checked.then_some(*value))
        .collect()
}

pub(crate) fn year(changes: &[FilterChange], position: i32, child: i32) -> Option<String> {
    let state = changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .find(|inner| inner.position == child)
        .and_then(|inner| inner.text_state.as_deref())?;
    let trimmed = state.trim();
    if trimmed.len() != 4 {
        return None;
    }
    let year = trimmed.parse::<i64>().ok()?;
    Some(year.clamp(YEAR_MIN, YEAR_MAX).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, inner: FilterChange) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(inner)),
            ..FilterChange::default()
        }
    }

    #[test]
    fn reads_the_sort_filter_with_its_default() {
        let default = sort(&[]);
        assert_eq!(default.index, 0);
        assert!(default.descending);

        let ascending = FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        let chosen = sort(&[ascending]);
        assert_eq!(chosen.index, 2);
        assert!(!chosen.descending);
    }

    #[test]
    fn collects_checked_group_values() {
        let changes = [
            change(
                1,
                FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                },
            ),
            change(
                1,
                FilterChange {
                    position: 3,
                    check_box_state: Some(false),
                    ..FilterChange::default()
                },
            ),
        ];
        assert_eq!(checked(&changes, 1, &TYPES), vec!["manhwa"]);
        assert_eq!(checked(&changes, 2, &STATUSES), Vec::<&str>::new());
    }

    #[test]
    fn coerces_years_into_range() {
        let text = |value: &str| {
            change(
                5,
                FilterChange {
                    position: 0,
                    text_state: Some(value.to_owned()),
                    ..FilterChange::default()
                },
            )
        };
        assert_eq!(year(&[text(" 2020 ")], 5, 0).as_deref(), Some("2020"));
        assert_eq!(year(&[text("1980")], 5, 0).as_deref(), Some("1990"));
        assert_eq!(year(&[text("2200")], 5, 0).as_deref(), Some("2100"));
        assert_eq!(year(&[text("202")], 5, 0), None);
        assert_eq!(year(&[text("abcd")], 5, 0), None);
        assert_eq!(year(&[text("2020")], 5, 1), None);
    }
}
