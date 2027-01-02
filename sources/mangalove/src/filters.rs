use ext_common::api::{Filter, FilterChange, TriState};
use url::Url;

use crate::dto::FilterData;

pub(crate) const FILTER_HINT: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";

const TYPES: &[(&str, &str)] = &[
    ("ja", "Манга"),
    ("ko", "Манхва"),
    ("zh", "Маньхуа"),
    ("en", "Авторские комиксы"),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("По релевантности", "relevance"),
    ("По популярности", "followedCount"),
    ("По рейтингу", "rating"),
    ("Новое на сайте", "siteLatest"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Выходит", "ongoing"),
    ("Завершено", "completed"),
    ("Пауза", "hiatus,paused"),
    ("Заброшено", "dropped"),
];

const AGE_OPTIONS: &[(&str, &str)] = &[("0+", "0"), ("6+", "6"), ("12+", "12"), ("16+", "16")];

const YEAR_OPTIONS: &[(&str, &str)] = &[
    ("С 2024", "2024-2099"),
    ("2020-2023", "2020-2023"),
    ("2015-2019", "2015-2019"),
    ("2010-2014", "2010-2014"),
    ("2000-2009", "2000-2009"),
    ("1990-1999", "1990-1999"),
    ("До 1990", "1900-1989"),
];

const CHAPTER_COUNT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Любое", None),
    ("Есть главы", Some("1")),
    ("от 10", Some("10")),
    ("от 50", Some("50")),
    ("от 100", Some("100")),
    ("от 200", Some("200")),
    ("от 500", Some("500")),
];

const GENRES: &[(&str, &str, Option<&str>)] = &[
    (
        "Action",
        "Экшен / Боевик",
        Some("391b0423-d847-456f-aff0-8b0cfc03066b"),
    ),
    (
        "Romance",
        "Романтика",
        Some("423e2eae-a7a2-4a8b-ac03-a8351462d71d"),
    ),
    (
        "Comedy",
        "Комедия",
        Some("4d32cc48-9f00-4cca-9b5a-a839f0764984"),
    ),
    (
        "Drama",
        "Драма",
        Some("b9af3a63-f058-46de-a9a0-e0c13906197a"),
    ),
    (
        "Fantasy",
        "Фэнтези",
        Some("cdc58593-87dd-415e-bbc0-2ec27bf404cc"),
    ),
    (
        "Horror",
        "Ужасы",
        Some("cdad7e68-1419-41dd-bdce-27753074a640"),
    ),
    (
        "Mystery",
        "Детектив / Мистика",
        Some("ee968100-4191-4968-93d3-f82d72be7e46"),
    ),
    (
        "Sci-Fi",
        "Научная фантастика",
        Some("256c8bd9-4904-4360-bf4f-508a76d67183"),
    ),
    (
        "Slice of Life",
        "Повседневность",
        Some("e5301a23-ebd9-49dd-a0cb-2add944c7fe9"),
    ),
    (
        "Sports",
        "Спорт",
        Some("69964a64-2f90-4d33-beeb-f3ed2875eb4c"),
    ),
    (
        "Thriller",
        "Триллер",
        Some("07251805-a27e-4d59-b488-f0bfbec15168"),
    ),
    (
        "Supernatural",
        "Сверхъестественное",
        Some("eabc5b4c-6aff-42f3-b657-3e90cbd00b75"),
    ),
    (
        "Adventure",
        "Приключения",
        Some("87cc87cd-a395-47af-b27a-93258283bbc6"),
    ),
    (
        "Historical",
        "Историческое",
        Some("33771934-028e-4cb3-8744-691e866a923e"),
    ),
    (
        "Mecha",
        "Меха",
        Some("50880a9d-5440-4732-9afb-8f457127e836"),
    ),
    (
        "Music",
        "Музыка",
        Some("f42fbf9e-188a-447b-9fdc-f19dc1e4d685"),
    ),
    (
        "Psychological",
        "Психология",
        Some("3b60b75c-a2d7-4860-ab56-05f391bb889c"),
    ),
    (
        "School Life",
        "Школа",
        Some("caaa44eb-cd40-4177-b930-79d3ef2afe87"),
    ),
    ("Seinen", "Сэйнэн", None),
    ("Shoujo", "Сёдзё", None),
    ("Shounen", "Сёнэн", None),
    (
        "Vampires",
        "Вампиры",
        Some("d7d1730f-6eb0-4ba6-9437-602cac38664c"),
    ),
    (
        "Isekai",
        "Исекай",
        Some("ace04997-f6bd-436e-b261-779182193d3d"),
    ),
    (
        "Harem",
        "Гарем",
        Some("aafb99c1-7f60-43fa-b75f-fc9502ce29c7"),
    ),
    (
        "Reverse Harem",
        "Обратный гарем",
        Some("65761a2a-415e-47f3-bef2-a9dababba7a6"),
    ),
    (
        "Martial Arts",
        "Боевые искусства",
        Some("799c202e-7daa-44eb-9cf7-8a3c0441531e"),
    ),
    (
        "Tragedy",
        "Трагедия",
        Some("f8f62932-27da-4fe4-8ee1-6779a8c5edba"),
    ),
    ("Ecchi", "Этти", None),
    ("Josei", "Дзёсей", None),
    (
        "Post-Apocalyptic",
        "Постапокалиптика",
        Some("9467335a-1b83-4497-9231-765337a00b96"),
    ),
    (
        "Reincarnation",
        "Реинкарнация",
        Some("0bc90acb-ccc1-44ca-a34a-b9f3a73259d0"),
    ),
    (
        "Time Travel",
        "Путешествия во времени",
        Some("292e862b-2d17-4062-90a2-0356caa4ae27"),
    ),
    (
        "Zombies",
        "Зомби",
        Some("631ef465-9aba-4afb-b0fc-ea10efe274a8"),
    ),
    (
        "Monster Girls",
        "Монстр-девочки",
        Some("dd1f77c5-dea9-4e2b-97ae-224af09caf99"),
    ),
    (
        "Monsters",
        "Монстры",
        Some("36fd93ea-e8b8-445e-b836-358f02b3d33d"),
    ),
    (
        "Demons",
        "Демоны",
        Some("39730448-9a5f-48a2-85b0-a70db87b1233"),
    ),
    (
        "Ghosts",
        "Призраки",
        Some("3bb26d85-09d5-4d2e-880c-c34b974339e9"),
    ),
    (
        "Magic",
        "Магия",
        Some("a1f53773-c69a-4ce5-8cab-fffcd90b1565"),
    ),
    (
        "Magical Girls",
        "Магические девочки",
        Some("81c836c9-914a-4eca-981a-560dad663e73"),
    ),
    (
        "Superhero",
        "Супергерой",
        Some("7064a261-a137-4d3a-8848-2d385de3a99c"),
    ),
    (
        "Survival",
        "Выживание",
        Some("5fff9cde-849c-4d78-aab0-0d52b2ee1d25"),
    ),
    (
        "Military",
        "Военное",
        Some("ac72833b-c4e9-4878-b9db-6c8a4a99444a"),
    ),
    (
        "Police",
        "Полиция",
        Some("df33b754-73a3-4c54-80e6-1a74a8058539"),
    ),
    (
        "Crime",
        "Криминал",
        Some("5ca48985-9a9d-4bd8-be29-80dc0303db72"),
    ),
    (
        "Mafia",
        "Мафия",
        Some("85daba54-a71c-4554-8a28-9901a8b0afad"),
    ),
    (
        "Ninja",
        "Ниндзя",
        Some("489dd859-9b61-4c37-af75-5b18e88daafc"),
    ),
    (
        "Samurai",
        "Самураи",
        Some("81183756-1453-4c81-aa9e-f6e1b63be016"),
    ),
    (
        "Office Workers",
        "Офисные работники",
        Some("92d6d951-ca5e-429c-ac78-451071cbf064"),
    ),
    (
        "Cooking",
        "Кулинария",
        Some("ea2bc92d-1c26-4930-9b7c-d5c0dc1b6869"),
    ),
    (
        "Medical",
        "Медицина",
        Some("c8cbe35b-1b2b-4a3f-9c37-db84c4514856"),
    ),
    (
        "Video Games",
        "Видеоигры",
        Some("9438db5a-7e2a-4ac0-b39e-e0d95a34b8a8"),
    ),
    (
        "Virtual Reality",
        "Виртуальная реальность",
        Some("8c86611e-fab7-4986-9dec-d1a2f44acdd5"),
    ),
    (
        "Traditional Games",
        "Настольные игры",
        Some("31932a7e-5b8e-49a6-9f12-2afa39dc544c"),
    ),
    (
        "Mahjong",
        "Маджонг",
        Some("cb562697-929f-4d28-9d66-6d3995bf2592"),
    ),
    (
        "Philosophical",
        "Философия",
        Some("b1e97889-25b4-4258-b28b-cd7f4d28ea9b"),
    ),
    (
        "Award Winning",
        "Награждённый",
        Some("0a39b5a1-b235-4886-a747-1d05d216532d"),
    ),
    (
        "Adaptation",
        "Экранизация",
        Some("f4122d1c-3b44-44d0-9936-ff7502c39ad3"),
    ),
    (
        "Aliens",
        "Инопланетяне",
        Some("e64f6742-c834-471d-8d72-dd51fc02b835"),
    ),
    (
        "Animals",
        "Животные",
        Some("3de8c75d-8ee3-48ff-98ee-e20a65c86451"),
    ),
    (
        "Anthology",
        "Антология",
        Some("51d83883-4103-437c-b4b1-731cb73d786c"),
    ),
    (
        "Crossdressing",
        "Кроссдрессинг",
        Some("9ab53f92-3eed-4e9b-903a-917c86035ee3"),
    ),
    (
        "Delinquents",
        "Хулиганы",
        Some("da2d50ca-3018-4cc0-ac7a-6b7d472a29ea"),
    ),
    (
        "Doujinshi",
        "Додзинси",
        Some("b13b2a48-c720-44a9-9c77-39c9979373fb"),
    ),
    (
        "Full Color",
        "Цветная",
        Some("f5ba408b-0e7a-484d-8d49-4e9125ac96de"),
    ),
    (
        "Gyaru",
        "Гяру",
        Some("fad12b5e-68ba-460e-b933-9ae8318f5b65"),
    ),
    (
        "Long Strip",
        "Длинная полоса",
        Some("3e2b8dae-350e-4ab8-a8ce-016e844b9f0d"),
    ),
    (
        "Oneshot",
        "Ваншот",
        Some("0234a31e-a729-4e28-9d6a-3f87c4966b9e"),
    ),
    (
        "Self-Published",
        "Самиздат",
        Some("891cf039-b895-47f0-9229-bef4c96eccd4"),
    ),
    (
        "Web Comic",
        "Веб-комикс",
        Some("e197df38-d0e7-43b5-9b09-2842d0c326dd"),
    ),
    ("Wuxia", "Уся", Some("acc803a4-c95a-4c22-86fc-eb6b582d82a2")),
    (
        "Villainess",
        "Злодейка",
        Some("d14322ac-4d6f-4e9b-afd9-629d5f4d8a41"),
    ),
    (
        "Gore",
        "Кровь",
        Some("b29d6a3d-1569-4e7a-8caf-7557bc92cd5d"),
    ),
];

pub(crate) fn type_label(lang: &str) -> Option<&'static str> {
    TYPES
        .iter()
        .find(|(code, _)| *code == lang)
        .map(|(_, label)| *label)
}

pub(crate) fn russian_genre(name: &str) -> Option<&'static str> {
    GENRES
        .iter()
        .find(|(english, _, _)| *english == name)
        .map(|(_, russian, _)| *russian)
}

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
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

pub(crate) fn build_filters(data: Option<&FilterData>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Сортировка".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Жанры".to_owned(),
            filters: GENRES
                .iter()
                .map(|(_, russian, _)| Filter::TriState {
                    name: (*russian).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ];
    if let Some(data) = data {
        filters.push(Filter::Group {
            name: "Теги".to_owned(),
            filters: data
                .tags
                .iter()
                .map(|tag| Filter::TriState {
                    name: tag.name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    let type_options: Vec<(&str, &str)> = TYPES.iter().map(|(code, name)| (*name, *code)).collect();
    filters.push(checkbox_group("Тип", &type_options));
    filters.push(checkbox_group("Статус", STATUS_OPTIONS));
    filters.push(checkbox_group("Возрастной рейтинг", AGE_OPTIONS));
    filters.push(checkbox_group("Год выпуска", YEAR_OPTIONS));
    filters.push(Filter::Select {
        name: "Количество глав".to_owned(),
        values: CHAPTER_COUNT_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });
    if let Some(data) = data {
        let mut values = vec!["Все".to_owned()];
        values.extend(data.teams.iter().map(|team| team.name.clone()));
        filters.push(Filter::Select {
            name: "Команда перевода".to_owned(),
            values,
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

fn append_csv(url: &mut Url, param: &str, values: &[String]) {
    if !values.is_empty() {
        url.query_pairs_mut().append_pair(param, &values.join(","));
    }
}

fn apply_checkbox_group(
    url: &mut Url,
    filters: &[FilterChange],
    position: i32,
    param: &str,
    options: &[(&str, &str)],
) {
    let mut selected = Vec::new();
    for change in filters {
        if change.position == position
            && let Some(inner) = change.group_change.as_deref()
            && inner.check_box_state == Some(true)
            && let Ok(index) = usize::try_from(inner.position)
            && let Some((_, value)) = options.get(index)
        {
            selected.push((*value).to_owned());
        }
    }
    append_csv(url, param, &selected);
}

pub(crate) fn apply_filters(url: &mut Url, filters: &[FilterChange], data: Option<&FilterData>) {
    let sort_index = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    if let Some((_, value)) = SORT_OPTIONS.get(sort_index) {
        url.query_pairs_mut().append_pair("sort", value);
    }

    let mut inc_tags = Vec::new();
    let mut exc_tags = Vec::new();
    let mut inc_genres = Vec::new();
    let mut exc_genres = Vec::new();
    for change in filters {
        if change.position == 1
            && let Some(inner) = change.group_change.as_deref()
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(&(name, _, id)) = GENRES.get(index)
            && let Some(state) = inner.tri_state
        {
            match (id, state) {
                (Some(tag_id), TriState::Include) => inc_tags.push(tag_id.to_owned()),
                (Some(tag_id), TriState::Exclude) => exc_tags.push(tag_id.to_owned()),
                (None, TriState::Include) => inc_genres.push(name.to_owned()),
                (None, TriState::Exclude) => exc_genres.push(name.to_owned()),
                (_, TriState::Ignore) => {}
            }
        }
    }
    append_csv(url, "included_tags", &inc_tags);
    append_csv(url, "excluded_tags", &exc_tags);
    append_csv(url, "included_genres", &inc_genres);
    append_csv(url, "excluded_genres", &exc_genres);

    let offset = i32::from(data.is_some());
    if let Some(data) = data {
        let mut site_inc = Vec::new();
        let mut site_exc = Vec::new();
        for change in filters {
            if change.position == 2
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(index) = usize::try_from(inner.position)
                && let Some(tag) = data.tags.get(index)
            {
                match inner.tri_state {
                    Some(TriState::Include) => site_inc.push(tag.id.to_string()),
                    Some(TriState::Exclude) => site_exc.push(tag.id.to_string()),
                    Some(TriState::Ignore) | None => {}
                }
            }
        }
        append_csv(url, "site_tags", &site_inc);
        append_csv(url, "site_tags_exc", &site_exc);
    }

    let type_options: Vec<(&str, &str)> = TYPES.iter().map(|(code, name)| (*name, *code)).collect();
    apply_checkbox_group(url, filters, 2 + offset, "original_language", &type_options);
    apply_checkbox_group(url, filters, 3 + offset, "status", STATUS_OPTIONS);
    apply_checkbox_group(url, filters, 4 + offset, "age_rating", AGE_OPTIONS);
    apply_checkbox_group(url, filters, 5 + offset, "years", YEAR_OPTIONS);

    if let Some(state) = filters
        .iter()
        .find(|change| change.position == 6 + offset)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        && let Some(&(_, Some(value))) = CHAPTER_COUNT_OPTIONS.get(state)
    {
        url.query_pairs_mut().append_pair("min_chapters", value);
    }

    if let Some(data) = data
        && let Some(state) = filters
            .iter()
            .find(|change| change.position == 8)
            .and_then(|change| change.select_state)
        && state > 0
        && let Ok(index) = usize::try_from(state - 1)
        && let Some(team) = data.teams.get(index)
    {
        url.query_pairs_mut().append_pair("team", &team.slug);
    }
}
