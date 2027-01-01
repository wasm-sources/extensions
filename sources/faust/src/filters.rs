use ext_common::api::{Filter, SortSelection};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Оцінками", "rating"),
    ("Популярністю", "popularity"),
    ("Алфавітом", "alphabet"),
    ("Останні оновлення", "updated"),
    ("Нові тайтли", "newest"),
];

pub(crate) const CATEGORIES: &[(&str, &str)] = &[
    ("Всі категорї", ""),
    ("Манґа", "Manga"),
    ("Манхва", "Manhwa"),
    ("Маньхва", "Manhua"),
    ("Ваншот", "Oneshot"),
    ("Вебкомікс", "Webcomic"),
    ("Доджінші", "Doujinshi"),
    ("Екстра", "Extra"),
    ("Комікс", "Comics"),
    ("Мальопис", "Malyopys"),
];

pub(crate) const TRANSLATION_STATUSES: &[(&str, &str)] = &[
    ("Будь-який статус", ""),
    ("Покинуто", "Inactive"),
    ("Перекладено", "Translated"),
    ("Перекладається", "Active"),
];

pub(crate) const PUBLICATION_STATUSES: &[(&str, &str)] = &[
    ("Будь-який статус", ""),
    ("Триває", "Ongoing"),
    ("Призупинено", "Paused"),
    ("Закінчено", "Completed"),
    ("Гіатус", "Hiatus"),
];

pub(crate) const AGE_STATUSES: &[(&str, &str)] = &[
    ("Будь-якa категорія", ""),
    ("Для всіх", "FitForAll"),
    ("13+", "ThirteenPlus"),
    ("16+", "SixteenPlus"),
    ("18+", "AdultsOnly"),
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

fn range(name: &str) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: vec![
            Filter::Text {
                name: "Від".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "До".to_owned(),
                default: String::new(),
            },
        ],
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Сортувати за".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 1,
                ascending: true,
            }),
        },
        Filter::Separator {
            name: String::new(),
        },
        select("Тип", CATEGORIES),
        select("Статус перекладу", TRANSLATION_STATUSES),
        select("Статус виходу", PUBLICATION_STATUSES),
        select("Вікова категорія", AGE_STATUSES),
        Filter::Separator {
            name: String::new(),
        },
        range("Кількість розділів"),
        Filter::Separator {
            name: String::new(),
        },
        range("Рік виходу"),
    ]
}

#[must_use]
pub(crate) fn value_at(values: &[(&'static str, &'static str)], index: usize) -> &'static str {
    values.get(index).map_or("", |(_, value)| *value)
}
