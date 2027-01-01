use ext_common::api::{Filter, FilterChange, SortSelection};

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("", "Все"),
    ("manga", "Манга"),
    ("manhwa", "Манхва"),
    ("manhua", "Маньхуа"),
    ("comic", "Комикс"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("", "Любой"),
    ("ongoing", "Онгоинг"),
    ("completed", "Завершён"),
    ("pause", "Приостановлен"),
];

pub(crate) const SORT_LABELS: &[&str] = &[
    "Популярное",
    "Дата обновления",
    "Дата добавления",
    "Рейтинг",
    "По алфавиту",
    "Год выпуска",
    "Кол-во глав",
];

pub(crate) const SORT_VALUES: &[&str] = &[
    "views",
    "updatedAt",
    "createdAt",
    "averageRating",
    "name",
    "releaseYear",
    "totalChapters",
];

pub(crate) const GENRE_HEADER: &str = "Жанры (могут не комбинироваться с текстовым поиском)";

pub(crate) const GENRES: &[&str] = &[
    "Азартные игры",
    "Алхимия",
    "Альтернативное настоящее",
    "Амнезия / Потеря памяти",
    "Ангелы",
    "Антигерой",
    "Апокалиптический",
    "Аристократия",
    "Армия",
    "Артефакты",
    "Безумие",
    "Бейсбол",
    "Бог",
    "Боги",
    "Боевик",
    "Боевое",
    "Боевые искусства",
    "Бои на мечах",
    "Борьба за власть",
    "Будущее",
    "Вампиры",
    "Ведьма",
    "Видеоигры",
    "Виртуальная реальность",
    "Владыка демонов",
    "Военный",
    "Война",
    "Волшебник / Маг",
    "Волшебные существа",
    "Всесильный главный герой",
    "Выживание",
    "Гарем",
    "Геймеры",
    "Героическое фэнтези",
    "Гильдии",
    "Главная героиня",
    "Главный герой мужчина",
    "Гоблины",
    "Горничная",
    "Городское фэнтези",
    "Гурман",
    "Гэг-юмор",
    "Гяру",
    "Девочки-волшебницы",
    "Девушки-монстры",
    "Демоны",
    "Детектив",
    "Дзёсей",
    "Драконы",
    "Драма",
    "Дружба",
    "Жестокий мир",
    "Завоевание мира",
    "Зверолюди",
    "Злодейка",
    "Зомби",
    "Игровые элементы",
    "Игры",
    "Империи",
    "Исекай",
    "Исторический",
    "История",
    "Киберпанк",
    "Комедия",
    "Королевские дела",
    "Космос",
    "Криминал / Преступники",
    "Кровь",
    "Культивация",
    "Легендарное оружие",
    "Лоли",
    "Магическая академия",
    "Магические существа",
    "Магия",
    "Мафия",
    "Медицина",
    "Месть",
    "Меха",
    "Милфы",
    "Мистика",
    "Монстры",
    "Мурим",
    "Навыки",
    "Наёмники",
    "Насилие",
    "Научная фантастика",
    "Нежить",
    "Ниндзя",
    "Обмен телами",
    "Огнестрельное оружие",
    "Отношения",
    "Офисные работники",
    "Пародия",
    "Перерождение",
    "Подземелье",
    "Политика",
    "Полиция",
    "Постапокалиптический",
    "Психологическое",
    "Путешествие во времени",
    "Рабы",
    "Ранги силы",
    "Регрессия",
    "Реинкарнация",
    "Робот",
    "Романтика",
    "Рыцари",
    "Самурай",
    "Сверхъестественное",
    "Сёдзё",
    "Секс",
    "Сёнэн",
    "Система",
    "Скрытие личности",
    "Спасение мира",
    "Спорт",
    "Средневековье",
    "Старшая школа",
    "Супер сила",
    "Супергерои",
    "Сэйнэн",
    "Сянься",
    "Трагедия",
    "Триллер",
    "Ужасы",
    "Умный главный герой",
    "Управление территорией",
    "Учитель",
    "Фантастика",
    "Фехтование",
    "Философия",
    "Фэнтези",
    "Хентай",
    "Хоррор",
    "Хулиганы",
    "Цундэрэ",
    "Шантаж",
    "Школа",
    "Школьная жизнь",
    "Шоу-бизнес",
    "Экшен",
    "Элементы юмора",
    "Эльфы",
    "Эротика",
    "Этти",
    "Якудза",
    "Яндере",
    "Япония",
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Тип".to_owned(),
            values: TYPES.iter().map(|(_, label)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Статус".to_owned(),
            values: STATUSES
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Sort {
            name: "Сортировка".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: GENRE_HEADER.to_owned(),
        },
        Filter::Group {
            name: "Жанры".to_owned(),
            filters: GENRES
                .iter()
                .map(|genre| Filter::CheckBox {
                    name: (*genre).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

fn select_state(changes: &[FilterChange], position: usize) -> usize {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn selected_type(changes: &[FilterChange]) -> Option<&'static str> {
    let (value, _) = TYPES.get(select_state(changes, 0))?;
    (!value.is_empty()).then_some(*value)
}

pub(crate) fn selected_status(changes: &[FilterChange]) -> Option<&'static str> {
    let (value, _) = STATUSES.get(select_state(changes, 1))?;
    (!value.is_empty()).then_some(*value)
}

pub(crate) fn sort_selection(changes: &[FilterChange]) -> (&'static str, bool) {
    let selection = changes
        .iter()
        .find(|change| change.position == 2)
        .and_then(|change| change.sort_state);
    let index = selection
        .and_then(|sort| usize::try_from(sort.index).ok())
        .unwrap_or(0);
    let ascending = selection.is_some_and(|sort| sort.ascending);
    (
        SORT_VALUES.get(index).copied().unwrap_or("views"),
        ascending,
    )
}

pub(crate) fn selected_genres(changes: &[FilterChange]) -> Vec<String> {
    let mut genres = Vec::new();
    for change in changes {
        if change.position != 5 {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        let Ok(position) = usize::try_from(inner.position) else {
            continue;
        };
        if let Some(name) = GENRES.get(position) {
            genres.push((*name).to_owned());
        }
    }
    genres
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
    fn the_filter_list_matches_the_original() {
        let list = filter_list();
        assert_eq!(list.len(), 6);
        match list.get(5).unwrap() {
            Filter::Group { name, filters } => {
                assert_eq!(name, "Жанры");
                assert_eq!(filters.len(), GENRES.len());
                assert_eq!(GENRES.len(), 148);
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. } => panic!("expected the genre group"),
        }
    }

    #[test]
    fn blank_select_values_are_dropped() {
        assert_eq!(selected_type(&[select(0, 0)]), None);
        assert_eq!(selected_type(&[select(0, 1)]), Some("manga"));
        assert_eq!(selected_status(&[select(1, 0)]), None);
        assert_eq!(selected_status(&[select(1, 3)]), Some("pause"));
    }

    #[test]
    fn the_sort_defaults_to_views_descending() {
        assert_eq!(sort_selection(&[]), ("views", false));
        let change = FilterChange {
            position: 2,
            sort_state: Some(SortSelection {
                index: 1,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        assert_eq!(sort_selection(&[change]), ("updatedAt", true));
    }
}
