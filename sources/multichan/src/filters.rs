use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

const STATUS_LABELS: &[&str] = &[
    "Все",
    "Перевод завершен",
    "Выпуск завершен",
    "Онгоинг",
    "Новые главы",
];
const STATUS_VALUES: &[&str] = &["", "all_done", "end", "ongoing", "new_ch"];
const SORT_LABELS: &[&str] = &["Дата", "Популярность", "Имя", "Главы"];
const GENRES: &[&str] = &[
    "18_плюс",
    "bdsm",
    "арт",
    "боевик",
    "боевые_искусства",
    "вампиры",
    "веб",
    "гарем",
    "гендерная_интрига",
    "героическое_фэнтези",
    "детектив",
    "дзёсэй",
    "додзинси",
    "драма",
    "игра",
    "инцест",
    "искусство",
    "история",
    "киберпанк",
    "кодомо",
    "комедия",
    "литРПГ",
    "махо-сёдзё",
    "меха",
    "мистика",
    "музыка",
    "научная_фантастика",
    "повседневность",
    "постапокалиптика",
    "приключения",
    "психология",
    "романтика",
    "самурайский_боевик",
    "сборник",
    "сверхъестественное",
    "сказка",
    "спорт",
    "супергерои",
    "сэйнэн",
    "сёдзё",
    "сёдзё-ай",
    "сёнэн",
    "сёнэн-ай",
    "тентакли",
    "трагедия",
    "триллер",
    "ужасы",
    "фантастика",
    "фурри",
    "фэнтези",
    "школа",
    "эротика",
    "юри",
    "яой",
    "ёнкома",
];
const STATUS_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 2;
const DEFAULT_SORT: SortSelection = SortSelection {
    index: 1,
    ascending: false,
};

pub(crate) struct Query {
    status: &'static str,
    sort_index: usize,
    ascending: bool,
    genres: Vec<(&'static str, bool)>,
}

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Статус".to_owned(),
            values: labels(STATUS_LABELS),
            default: 0,
        },
        Filter::Sort {
            name: "Сортировка".to_owned(),
            values: labels(SORT_LABELS),
            default: Some(DEFAULT_SORT),
        },
        Filter::Group {
            name: "Тэги".to_owned(),
            filters: GENRES
                .iter()
                .map(|genre| Filter::TriState {
                    name: (*genre).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ]
}

fn labels(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn change_at(changes: &[FilterChange], position: i32) -> Option<&FilterChange> {
    changes.iter().find(|change| change.position == position)
}

pub(crate) fn query(changes: &[FilterChange]) -> Query {
    let status = change_at(changes, STATUS_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| STATUS_VALUES.get(index).copied())
        .unwrap_or("");
    let sort = change_at(changes, SORT_POSITION)
        .and_then(|change| change.sort_state)
        .unwrap_or(DEFAULT_SORT);
    let sort_index = usize::try_from(sort.index)
        .ok()
        .filter(|index| *index < SORT_LABELS.len())
        .unwrap_or(1);
    Query {
        status,
        sort_index,
        ascending: sort.ascending,
        genres: genre_states(changes),
    }
}

fn genre_states(changes: &[FilterChange]) -> Vec<(&'static str, bool)> {
    let mut states = vec![TriState::Ignore; GENRES.len()];
    let children = changes
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
        .filter_map(|change| change.group_change.as_deref());
    for child in children {
        let index = usize::try_from(child.position).ok();
        if let (Some(index), Some(value)) = (index, child.tri_state)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = value;
        }
    }
    GENRES
        .iter()
        .zip(states)
        .filter_map(|(genre, state)| match state {
            TriState::Include => Some((*genre, false)),
            TriState::Exclude => Some((*genre, true)),
            TriState::Ignore => None,
        })
        .collect()
}

fn pick(options: &[&'static str], index: usize) -> &'static str {
    options.get(index).copied().unwrap_or("")
}

pub(crate) fn listing_path(base: &str, page: i32, query: &Query) -> String {
    let offset = 20 * (page - 1);
    let status = query.status;
    let status_param = !(query.ascending && query.sort_index == 0);
    let index = query.sort_index;
    if query.genres.is_empty() {
        let order = if query.ascending {
            pick(
                &[
                    "manga/new",
                    "manga/new&n=favasc",
                    "manga/new&n=abcdesc",
                    "manga/new&n=chasc",
                ],
                index,
            )
        } else {
            pick(
                &["manga/new&n=dateasc", "mostfavorites", "catalog", "sortch"],
                index,
            )
        };
        return if status_param {
            format!("{base}/{order}?offset={offset}&status={status}")
        } else {
            format!("{base}/{order}/{status}?offset={offset}")
        };
    }
    let order = if query.ascending {
        pick(&["", "&n=favasc", "&n=abcdesc", "&n=chasc"], index)
    } else {
        pick(
            &["&n=dateasc", "&n=favdesc", "&n=abcasc", "&n=chdesc"],
            index,
        )
    };
    let tags = query
        .genres
        .iter()
        .map(|(id, excluded)| format!("{}{id}+", if *excluded { "-" } else { "" }))
        .collect::<Vec<_>>()
        .concat();
    let tags = tags.strip_suffix('+').unwrap_or(&tags);
    if status_param {
        format!("{base}/tags/{tags}{order}?offset={offset}&status={status}")
    } else {
        format!("{base}/tags/{status}/{tags}/{order}?offset={offset}")
    }
}
