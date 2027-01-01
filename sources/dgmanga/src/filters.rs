use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Антиутопія", "Антиутопія"),
    ("Антологія", "Антологія"),
    ("Апокаліпсис", "Апокаліпсис"),
    ("Бойовик", "Бойовик"),
    ("Бойові мистецтва", "Бойові мистецтва"),
    ("Виживання", "Виживання"),
    ("Гарем", "Гарем"),
    ("Дарк романтика", "Дарк романтика"),
    ("Детектив", "Детектив"),
    ("Джьосей", "Джьосей"),
    ("Для дітей", "Для дітей"),
    ("Доджінші", "Доджінші"),
    ("Драма", "Драма"),
    ("Еротика", "Еротика"),
    ("Еччі", "Еччі"),
    ("Жахи", "Жахи"),
    ("Жорстокість", "Жорстокість"),
    ("Зворотній гарем", "Зворотній гарем"),
    ("Зміна статі", "Зміна статі"),
    ("Ігри", "Ігри"),
    ("Ісекай", "Ісекай"),
    ("Історичний сеттинг", "Історичний сеттинг"),
    ("Іяшікей", "Іяшікей"),
    ("Йонкома", "Йонкома"),
    ("Кодомомуке", "Кодомомуке"),
    ("Комедія", "Комедія"),
    ("Космос", "Космос"),
    ("Махо-шьоджьо", "Махо-шьоджьо"),
    ("Махо-шьонен", "Махо-шьонен"),
    ("Меха", "Меха"),
    ("Містика", "Містика"),
    ("Надприродне", "Надприродне"),
    ("Наукова фантастика", "Наукова фантастика"),
    ("Омегаверс", "Омегаверс"),
    ("Пародія", "Пародія"),
    ("Повсякденність", "Повсякденність"),
    ("Постапокаліптика", "Постапокаліптика"),
    ("Пригоди", "Пригоди"),
    ("Психологія", "Психологія"),
    ("Романтика", "Романтика"),
    ("Сейнен", "Сейнен"),
    ("Сентай", "Сентай"),
    ("Сентай", "Сентай"),
    ("Трагедія", "Трагедія"),
    ("Трилер", "Трилер"),
    ("Університет", "Університет"),
    ("Утопія", "Утопія"),
    ("Фантастика", "Фантастика"),
    ("Фентезі", "Фентезі"),
    ("Філософія", "Філософія"),
    ("Школа", "Школа"),
    ("Шьоджьо", "Шьоджьо"),
    ("Шьоджьо-ай", "Шьоджьо-ай"),
    ("Шьонен", "Шьонен"),
    ("Шьонен-ай", "Шьонен-ай"),
    ("Юрі", "Юрі"),
    ("Яой", "Яой"),
];

pub(crate) const TAGS: &[(&str, &str)] = &[
    ("Адаптація", "Адаптація"),
    ("Академія", "Академія"),
    ("Ангст", "Ангст"),
    ("Аристократія", "Аристократія"),
    ("Артефакти", "Артефакти"),
    ("Бара", "Бара"),
    ("БДСМ", "БДСМ"),
    ("Божевілля", "Божевілля"),
    ("Бої", "Бої"),
    ("Бої на мечах", "Бої на мечах"),
    ("Вампіри", "Вампіри"),
    ("Відео-ігри", "Відео-ігри"),
    ("Війна", "Війна"),
    ("Віртуальна реальність", "Віртуальна реальність"),
    ("Втрата пам'яті", "Втрата пам'яті"),
    ("Вуличні бої", "Вуличні бої"),
    ("Габаритний актив", "Габаритний актив"),
    ("Габаритний пасив", "Габаритний пасив"),
    ("ГГ жінка", "ГГ жінка"),
    ("ГГ чоловік", "ГГ чоловік"),
    ("Гендерна інтрига", "Гендерна інтрига"),
    ("Ґідверс", "Ґідверс"),
    ("Гільдії", "Гільдії"),
    ("Ґяру", "Ґяру"),
    ("Демони", "Демони"),
    ("Діти", "Діти"),
    ("Дорослі стосунки", "Дорослі стосунки"),
    ("Дружба", "Дружба"),
    ("Друзі дитинства", "Друзі дитинства"),
    ("Епізод життя", "Епізод життя"),
    ("Еспери", "Еспери"),
    ("Звірі", "Звірі"),
    ("Звіролюди", "Звіролюди"),
    ("Злочини", "Злочини"),
    ("Знущання", "Знущання"),
    ("Зомбі", "Зомбі"),
    ("Зрада", "Зрада"),
    ("Кінки", "Кінки"),
    ("Кохання", "Кохання"),
    ("Культивація", "Культивація"),
    ("Куховарення", "Куховарення"),
    ("Лиходії", "Лиходії"),
    ("Любовний квадрат", "Любовний квадрат"),
    ("Любовний трикутник", "Любовний трикутник"),
    ("Магія", "Магія"),
    ("Медицина", "Медицина"),
    ("Мистецтво", "Мистецтво"),
    ("Міфічні істоти", "Міфічні істоти"),
    ("Молодший актив", "Молодший актив"),
    ("Молодший пасив", "Молодший пасив"),
    ("Музика", "Музика"),
    ("Насилля", "Насилля"),
    ("Непорозуміння", "Непорозуміння"),
    ("Нерозділене кохання", "Нерозділене кохання"),
    ("Нінджя", "Нінджя"),
    ("Обмін тілами", "Обмін тілами"),
    ("Одержимість", "Одержимість"),
    ("Офісні працівники", "Офісні працівники"),
    ("Парапсихологія", "Парапсихологія"),
    ("Перше кохання", "Перше кохання"),
    ("Підземелля", "Підземелля"),
    ("Підняття вежею", "Підняття вежею"),
    ("Політика", "Політика"),
    ("Поліція", "Поліція"),
    ("Прибульці", "Прибульці"),
    ("Привиди", "Привиди"),
    ("Провідники", "Провідники"),
    ("Регресія", "Регресія"),
    ("Реінкарнація", "Реінкарнація"),
    ("Ретро", "Ретро"),
    ("Різниця у віці", "Різниця у віці"),
    ("Саб-дом", "Саб-дом"),
    ("Садизм-мазохізм", "Садизм-мазохізм"),
    ("Самураї", "Самураї"),
    ("Система", "Система"),
    ("Старший актив", "Старший актив"),
    ("Старший пасив", "Старший пасив"),
    ("Стрибок у часі", "Стрибок у часі"),
    ("Суперсили", "Суперсили"),
    ("Сучасність", "Сучасність"),
    ("Тентаклі", "Тентаклі"),
    ("Трансгендери", "Трансгендери"),
    ("Фетишизм", "Фетишизм"),
    ("Цундере", "Цундере"),
    ("Чарівники", "Чарівники"),
    ("Чудовиська", "Чудовиська"),
    ("Шоубіз", "Шоубіз"),
    ("Якудзи", "Якудзи"),
    ("Янголи", "Янголи"),
    ("Яндере", "Яндере"),
];

const ORDER: &[(&str, &str); 4] = &[
    ("Популярністю", "popular"),
    ("Оновленням", "updated"),
    ("Алфавітом", "alphabetical"),
    ("Рейтингом", "rating"),
];
const KINDS: &[(&str, &str)] = &[
    ("Всі", ""),
    ("Манґа", "manga"),
    ("Манхва", "manhwa"),
    ("Маньхва", "manhua"),
    ("Вестерн", "western"),
    ("Мальопис", "Мальописи"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Будь-який статус", ""),
    ("Видається", "Видається"),
    ("Завершено", "Завершено"),
    ("Анонс", "Анонс"),
    ("Призупинено", "Призупинено"),
];
const TRANSLATIONS: &[(&str, &str)] = &[
    ("Будь-який статус", ""),
    ("Перекладається", "Перекладається"),
    ("Завершено", "Завершено"),
    ("Покинуто", "Покинуто"),
];
const LICENSES: &[(&str, &str)] = &[
    ("Всі", ""),
    ("Тільки ліцензовані", "true"),
    ("Без ліцензії", "false"),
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

fn group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Сортувати за", ORDER, 3),
        group("Жанри", GENRES),
        Filter::Separator {
            name: String::new(),
        },
        group("Теги", TAGS),
        select("Тип", KINDS, 0),
        select("Статус тайтлу", STATUSES, 0),
        select("Статус перекладу", TRANSLATIONS, 0),
        select("Ліцензія", LICENSES, 0),
    ]
}

#[derive(Default)]
pub(crate) struct SearchState {
    order: usize,
    genres: Vec<bool>,
    tags: Vec<bool>,
    kind: usize,
    status: usize,
    translation: usize,
    license: usize,
}

impl SearchState {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            order: 3,
            genres: vec![false; GENRES.len()],
            tags: vec![false; TAGS.len()],
            ..Self::default()
        }
    }

    pub(crate) fn apply(&mut self, change: &FilterChange) {
        match usize::try_from(change.position).ok() {
            Some(0) => self.order = select_index(change, ORDER.len(), self.order),
            Some(1) => apply_group(&mut self.genres, change),
            Some(3) => apply_group(&mut self.tags, change),
            Some(4) => self.kind = select_index(change, KINDS.len(), self.kind),
            Some(5) => self.status = select_index(change, STATUSES.len(), self.status),
            Some(6) => {
                self.translation = select_index(change, TRANSLATIONS.len(), self.translation);
            }
            Some(7) => self.license = select_index(change, LICENSES.len(), self.license),
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn params(&self) -> Vec<(&'static str, String)> {
        let mut params = vec![(
            "sort",
            ORDER.get(self.order).unwrap_or(&ORDER[0]).1.to_owned(),
        )];
        push_group(&mut params, "genres", GENRES, &self.genres);
        push_group(&mut params, "tags", TAGS, &self.tags);
        push_select(&mut params, "type", KINDS, self.kind);
        push_select(&mut params, "status", STATUSES, self.status);
        push_select(
            &mut params,
            "translation_status",
            TRANSLATIONS,
            self.translation,
        );
        push_select(&mut params, "isLicensed", LICENSES, self.license);
        params
    }
}

fn select_index(change: &FilterChange, len: usize, fallback: usize) -> usize {
    change
        .select_state
        .and_then(|state| usize::try_from(state).ok())
        .filter(|&index| index < len)
        .unwrap_or(fallback)
}

fn apply_group(target: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Some(value) = inner.check_box_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn push_group(
    params: &mut Vec<(&'static str, String)>,
    key: &'static str,
    options: &[(&str, &str)],
    selected: &[bool],
) {
    let values: Vec<&str> = options
        .iter()
        .zip(selected)
        .filter(|(_, checked)| **checked)
        .map(|((_, value), _)| *value)
        .collect();
    if !values.is_empty() {
        params.push((key, values.join(",")));
    }
}

fn push_select(
    params: &mut Vec<(&'static str, String)>,
    key: &'static str,
    options: &[(&str, &str)],
    index: usize,
) {
    let value = options.get(index).map_or("", |pair| pair.1);
    if !value.is_empty() {
        params.push((key, value.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_list_matches_the_original_layout() {
        let list = filter_list();
        assert_eq!(list.len(), 8);
        assert!(
            matches!(list.first().unwrap(), Filter::Select { name, default, .. } if name == "Сортувати за" && *default == 3)
        );
        assert!(matches!(list.get(2).unwrap(), Filter::Separator { .. }));
    }

    #[test]
    fn search_defaults_to_rating_sort() {
        let state = SearchState::new();
        assert_eq!(state.params(), vec![("sort", "rating".to_owned())]);
    }

    #[test]
    fn selected_filters_follow_the_original_param_order() {
        let mut state = SearchState::new();
        state.apply(&FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        });
        state.apply(&FilterChange {
            position: 1,
            group_change: Some(Box::new(FilterChange {
                position: 12,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        });
        state.apply(&FilterChange {
            position: 4,
            select_state: Some(2),
            ..FilterChange::default()
        });
        assert_eq!(
            state.params(),
            vec![
                ("sort", "updated".to_owned()),
                ("genres", "Драма".to_owned()),
                ("type", "manhwa".to_owned()),
            ]
        );
    }
}
