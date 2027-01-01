use ext_common::api::{Filter, FilterChange};

pub(crate) const FILTER_FETCH_HINT: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";

pub(crate) const SORTS: [(&str, &str); 6] = [
    ("По дате добавления", "added"),
    ("По обновлению глав", "updated"),
    ("По рейтингу", "rating"),
    ("По популярности", "popular"),
    ("По количеству глав", "chapters"),
    ("По году выпуска", "year"),
];

pub(crate) const STATUSES: [(&str, &str); 4] = [
    ("Все", ""),
    ("Онгоинг", "ONGOING"),
    ("Завершён", "COMPLETED"),
    ("Хиатус", "HIATUS"),
];

pub(crate) const TYPES: [(&str, &str); 5] = [
    ("Все", ""),
    ("Манга", "MANGA"),
    ("Манхва", "MANHWA"),
    ("Маньхуа", "MANHUA"),
    ("Западный комикс", "WESTERN"),
];

pub(crate) const AGE_RATINGS: [(&str, &str); 3] =
    [("Все", ""), ("Без 18+", "sfw"), ("Только 18+", "adult")];

pub(crate) const YEARS: [(&str, &str); 24] = [
    ("Все годы", ""),
    ("2026", "2026"),
    ("2025", "2025"),
    ("2024", "2024"),
    ("2023", "2023"),
    ("2022", "2022"),
    ("2021", "2021"),
    ("2020", "2020"),
    ("2019", "2019"),
    ("2018", "2018"),
    ("2017", "2017"),
    ("2016", "2016"),
    ("2015", "2015"),
    ("2014", "2014"),
    ("2013", "2013"),
    ("2012", "2012"),
    ("2011", "2011"),
    ("2010", "2010"),
    ("2005", "2005"),
    ("2002", "2002"),
    ("1998", "1998"),
    ("1997", "1997"),
    ("1989", "1989"),
    ("1977", "1977"),
];

pub(crate) const SORT_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;
pub(crate) const TYPE_POSITION: i32 = 2;
pub(crate) const AGE_RATING_POSITION: i32 = 3;
pub(crate) const YEAR_POSITION: i32 = 4;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Сортировка", &SORTS, 3),
        select("Статус", &STATUSES, 0),
        select("Тип", &TYPES, 0),
        select("Возрастной рейтинг", &AGE_RATINGS, 0),
        select("Год выпуска", &YEARS, 0),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        },
    ]
}

fn select(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

#[must_use]
pub(crate) fn selected(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
    default: usize,
) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < options.len())
        .unwrap_or(default);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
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
    fn the_filter_list_leads_with_the_sort_select() {
        let filters = filters();
        assert!(matches!(
            filters.first(),
            Some(Filter::Select { name, default: 3, .. }) if name == "Сортировка"
        ));
        assert!(
            matches!(filters.get(6), Some(Filter::Header { name }) if name == FILTER_FETCH_HINT)
        );
    }

    #[test]
    fn selections_fall_back_to_the_filter_default() {
        assert_eq!(selected(&[], SORT_POSITION, &SORTS, 3), "popular");
        assert_eq!(
            selected(&[change(0, 1)], SORT_POSITION, &SORTS, 3),
            "updated"
        );
        assert_eq!(
            selected(&[change(0, 99)], SORT_POSITION, &SORTS, 3),
            "popular"
        );
        assert_eq!(
            selected(&[change(1, 2)], STATUS_POSITION, &STATUSES, 0),
            "COMPLETED"
        );
        assert_eq!(
            selected(&[change(2, 4)], TYPE_POSITION, &TYPES, 0),
            "WESTERN"
        );
    }
}
