use ext_common::api::{Filter, FilterChange, TriState};

use crate::dto::SearchFilter;

pub(crate) const SORTS: [(&str, &str); 3] = [
    ("За оновленнями", "lastUpdated"),
    ("За кількістю вподобайок", "likes"),
    ("За кількістю переглядів", "views"),
];

pub(crate) const DISPLAY_TYPES: [(&str, &str); 9] = [
    ("Всі типи", ""),
    ("Артбук", "Артбук"),
    ("Вебкомікс", "Вебкомікс"),
    ("Графічний роман", "Графічний роман"),
    ("Мальопис", "Мальопис"),
    ("Манхва", "Манхва"),
    ("Маньхва", "Маньхва"),
    ("Манґа", "Манґа"),
    ("Новела", "Новела"),
];

pub(crate) const HIDDEN_TYPES: [&str; 8] = [
    "Артбук",
    "Вебкомікс",
    "Графічний роман",
    "Мальопис",
    "Манхва",
    "Маньхва",
    "Манґа",
    "Новела",
];

pub(crate) const GENRES: [&str; 44] = [
    "Апокаліпсис",
    "Ваншот",
    "Вестерн",
    "Героїчне фентезі",
    "Готика",
    "Деменція",
    "Детектив",
    "Джьосей",
    "Доджінші",
    "Драма",
    "Екшн",
    "Еротика",
    "Еччі",
    "Жахи",
    "Ісекай",
    "Історія",
    "Йонкома",
    "Комедія",
    "Магія",
    "Махо-шьоджьо",
    "Махо-шьонен",
    "Меха",
    "Містика",
    "Наукова фантастика",
    "Омегаверс",
    "Пародія",
    "Повсякденність",
    "Постапокаліпсис",
    "Пригоди",
    "Психологія",
    "Романтика",
    "Сейнен",
    "Спокон",
    "Трагедія",
    "Триллер",
    "Фантастика",
    "Фентезі",
    "Філософія",
    "Шьоджьо",
    "Шьоджьо-ай",
    "Шьонен",
    "Шьонен-ай",
    "Юрі",
    "Яой",
];

pub(crate) const TAGS: [&str; 52] = [
    "Авторська робота",
    "Аристократія",
    "Артефакти",
    "Божевілля",
    "Бойові мистецтва",
    "Бої на мечах",
    "Брат і сестра",
    "Вампіри",
    "Вигодовування",
    "Виживання",
    "Війна",
    "ГГ жінка",
    "ГГ чоловік",
    "Гарем",
    "Гільдії",
    "Демони",
    "Для дітей",
    "Дружба",
    "Жорстокість",
    "Звіролюди",
    "Зміна статі",
    "Імперії",
    "Казка",
    "Космос",
    "Культивація",
    "Кіберпанк",
    "Магія",
    "Машини",
    "Медицина",
    "Музика",
    "Мурім",
    "Надприродне",
    "Неко",
    "Парапсихологія",
    "Побут",
    "Подорожі у часі",
    "Політика",
    "Помста",
    "Пригоди",
    "Підземелля",
    "Реїнкарнація",
    "Самураї",
    "Система",
    "Спорт",
    "Суперсила",
    "Тварини",
    "Фурі",
    "Чарівники",
    "Чудовиська",
    "Школа",
    "Шматочок життя",
    "Якудза",
];

pub(crate) const STATUSES: [(&str, &str); 6] = [
    ("Будь-який статус", ""),
    ("Анонс", "Анонс"),
    ("Завершено", "Завершено"),
    ("Онґоїнґ", "Онґоїнґ"),
    ("Покинуто", "Покинуто"),
    ("Призупинено", "Призупинено"),
];

pub(crate) const TRANSLATIONS: [(&str, &str); 6] = [
    ("Будь-який статус", ""),
    ("Анонс", "Анонс"),
    ("Завершено", "Завершено"),
    ("Перекладається", "Перекладається"),
    ("Покинуто", "Покинуто"),
    ("Призупинено", "Призупинено"),
];

pub(crate) const CONTENT_TYPES: [(&str, &str); 3] = [
    ("Весь контент, без обмежень", "all"),
    ("Без контенту 18+", "NOT_IN"),
    ("Лише 18+", "IN"),
];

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

fn tri_state_group(name: &str, options: &[&str]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|option| Filter::TriState {
                name: (*option).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn build(blocked_genres: &[String], blocked_types: &[String]) -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Сортувати за".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(ext_common::api::SortSelection {
                index: 1,
                ascending: false,
            }),
        },
        select("Тип (відобразити)", &DISPLAY_TYPES, 0),
        Filter::Group {
            name: "Тип (приховати)".to_owned(),
            filters: HIDDEN_TYPES
                .iter()
                .map(|option| Filter::CheckBox {
                    name: (*option).to_owned(),
                    default: blocked_types.iter().any(|blocked| blocked == option),
                })
                .collect(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Жанри".to_owned(),
            filters: GENRES
                .iter()
                .map(|option| Filter::TriState {
                    name: (*option).to_owned(),
                    default: if blocked_genres.iter().any(|blocked| blocked == option) {
                        TriState::Exclude
                    } else {
                        TriState::Ignore
                    },
                })
                .collect(),
        },
        Filter::Separator {
            name: String::new(),
        },
        tri_state_group("Категорії", &TAGS),
        select("Статус", &STATUSES, 0),
        select("Переклад", &TRANSLATIONS, 0),
        select("Тип контенту", &CONTENT_TYPES, 0),
    ]
}

pub(crate) struct SearchState {
    pub sort_by: String,
    pub sort_order: String,
    pub filters: Vec<SearchFilter>,
}

fn select_id(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> Option<String> {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < options.len())
        .unwrap_or(0);
    options
        .get(index)
        .map(|(_, value)| (*value).to_owned())
        .filter(|value| !value.trim().is_empty())
}

fn group_states(
    changes: &[FilterChange],
    position: i32,
    defaults: impl Fn(usize) -> TriState,
    len: usize,
) -> Vec<TriState> {
    let mut state: Vec<TriState> = (0..len).map(defaults).collect();
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.tri_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = value;
        }
    }
    state
}

fn group_checked(
    changes: &[FilterChange],
    position: i32,
    defaults: impl Fn(usize) -> bool,
    len: usize,
) -> Vec<bool> {
    let mut state: Vec<bool> = (0..len).map(defaults).collect();
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = value;
        }
    }
    state
}

fn split(values: Vec<TriState>, options: &[&str], wanted: TriState) -> Option<Vec<String>> {
    let selected: Vec<String> = options
        .iter()
        .zip(values)
        .filter(|(_, value)| *value == wanted)
        .map(|(option, _)| (*option).to_owned())
        .collect();
    (!selected.is_empty()).then_some(selected)
}

fn filter_of(name: &str, operator: &str, values: Vec<String>) -> SearchFilter {
    SearchFilter {
        by: name.to_owned(),
        operator: operator.to_owned(),
        value: values,
    }
}

pub(crate) fn search_state(
    changes: &[FilterChange],
    blocked_genres: &[String],
    blocked_types: &[String],
) -> SearchState {
    let mut sort_by = "likes";
    let mut sort_order = "DESC";
    if let Some(selection) = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
    {
        if let Some((_, key)) = usize::try_from(selection.index)
            .ok()
            .and_then(|index| SORTS.get(index))
        {
            sort_by = *key;
        }
        sort_order = if selection.ascending { "ASC" } else { "DESC" };
    }
    let mut filters = Vec::new();
    if let Some(value) = select_id(changes, 1, &DISPLAY_TYPES) {
        filters.push(filter_of("type", "EQUAL", vec![value]));
    }
    let hidden = group_checked(
        changes,
        2,
        |index| {
            HIDDEN_TYPES
                .get(index)
                .is_some_and(|option| blocked_types.iter().any(|blocked| blocked == option))
        },
        HIDDEN_TYPES.len(),
    );
    let hidden_values: Vec<String> = HIDDEN_TYPES
        .iter()
        .zip(hidden)
        .filter(|(_, checked)| *checked)
        .map(|(option, _)| (*option).to_owned())
        .collect();
    if !hidden_values.is_empty() {
        filters.push(filter_of("type", "NOT_IN", hidden_values));
    }
    let genre_states = group_states(
        changes,
        4,
        |index| {
            if GENRES
                .get(index)
                .is_some_and(|option| blocked_genres.iter().any(|blocked| blocked == option))
            {
                TriState::Exclude
            } else {
                TriState::Ignore
            }
        },
        GENRES.len(),
    );
    if let Some(values) = split(genre_states.clone(), &GENRES, TriState::Include) {
        filters.push(filter_of("genres", "ALL", values));
    }
    if let Some(values) = split(genre_states, &GENRES, TriState::Exclude) {
        filters.push(filter_of("genres", "NOT_IN", values));
    }
    let tag_states = group_states(changes, 6, |_| TriState::Ignore, TAGS.len());
    if let Some(values) = split(tag_states.clone(), &TAGS, TriState::Include) {
        filters.push(filter_of("tags", "ALL", values));
    }
    if let Some(values) = split(tag_states, &TAGS, TriState::Exclude) {
        filters.push(filter_of("tags", "NOT_IN", values));
    }
    if let Some(value) = select_id(changes, 7, &STATUSES) {
        filters.push(filter_of("titleStatus", "EQUAL", vec![value]));
    }
    if let Some(value) = select_id(changes, 8, &TRANSLATIONS) {
        filters.push(filter_of("translationStatus", "EQUAL", vec![value]));
    }
    if let Some(value) = select_id(changes, 9, &CONTENT_TYPES)
        && value != "all"
    {
        filters.push(filter_of("adult", &value, vec!["18+".to_owned()]));
    }
    SearchState {
        sort_by: sort_by.to_owned(),
        sort_order: sort_order.to_owned(),
        filters,
    }
}

pub(crate) fn preference_filters(
    blocked_genres: &[String],
    blocked_types: &[String],
    content: &str,
) -> Vec<SearchFilter> {
    let mut filters = Vec::new();
    if !blocked_types.is_empty() {
        filters.push(filter_of("type", "NOT_IN", blocked_types.to_vec()));
    }
    if !blocked_genres.is_empty() {
        filters.push(filter_of("genres", "NOT_IN", blocked_genres.to_vec()));
    }
    if content != "all" {
        filters.push(filter_of("adult", content, vec!["18+".to_owned()]));
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_change(position: i32, child: i32, value: TriState) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                tri_state: Some(value),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn keeps_the_default_hidden_type_in_the_request() {
        let blocked = vec!["Новела".to_owned()];
        let state = search_state(&[], &[], &blocked);
        assert_eq!(state.sort_by, "likes");
        assert_eq!(state.sort_order, "DESC");
        assert_eq!(state.filters.len(), 1);
        assert_eq!(state.filters.first().unwrap().by, "type");
        assert_eq!(state.filters.first().unwrap().operator, "NOT_IN");
        assert_eq!(
            state.filters.first().unwrap().value,
            vec!["Новела".to_owned()]
        );
    }

    #[test]
    fn reads_the_sort_choice() {
        let change = FilterChange {
            position: 0,
            sort_state: Some(ext_common::api::SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        let state = search_state(&[change], &[], &[]);
        assert_eq!(state.sort_by, "views");
        assert_eq!(state.sort_order, "ASC");
    }

    #[test]
    fn splits_included_and_excluded_genres() {
        let changes = [
            group_change(4, 0, TriState::Include),
            group_change(4, 1, TriState::Exclude),
        ];
        let state = search_state(&changes, &[], &[]);
        assert_eq!(state.filters.first().unwrap().by, "genres");
        assert_eq!(state.filters.first().unwrap().operator, "ALL");
        assert_eq!(
            state.filters.first().unwrap().value,
            vec!["Апокаліпсис".to_owned()]
        );
        assert_eq!(state.filters.get(1).unwrap().operator, "NOT_IN");
        assert_eq!(
            state.filters.get(1).unwrap().value,
            vec!["Ваншот".to_owned()]
        );
    }

    #[test]
    fn starts_blocked_genres_out_of_the_results() {
        let blocked = vec!["Драма".to_owned()];
        let state = search_state(&[], &blocked, &[]);
        assert_eq!(state.filters.first().unwrap().by, "genres");
        assert_eq!(state.filters.first().unwrap().operator, "NOT_IN");
        assert_eq!(state.filters.first().unwrap().value, blocked);
    }
}
