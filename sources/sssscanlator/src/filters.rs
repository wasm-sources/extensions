use ext_common::api::{Filter, FilterChange};

const SORT_POSITION: i32 = 0;
const TYPE_POSITION: i32 = 1;
const STATUS_POSITION: i32 = 2;
const GENRE_POSITION: i32 = 3;
const FILTER_FETCH_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Mais recentes", "newest"),
    ("Mais populares", "popular"),
    ("Melhor nota", "rating"),
    ("A-Z", "az"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Mangá", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
    ("Novel", "NOVEL"),
    ("Yaoi", "YAOI"),
    ("Yuri", "YURI"),
    ("Shoujo", "SHOUJO"),
    ("English", "ENGLISH"),
    ("Webtoon", "WEBTOON"),
    ("Doujinshi", "DOUJINSHI"),
    ("Hentai", "HENTAI"),
    ("Pornhwa", "PORNHWA"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Em lançamento", "ONGOING"),
    ("Completo", "COMPLETED"),
    ("Hiato", "HIATUS"),
    ("Cancelado", "CANCELED"),
];

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filter_list(genres: Option<&[String]>) -> Vec<Filter> {
    let mut filters = vec![
        select("Ordenar por", SORT_OPTIONS),
        select("Tipo", TYPE_OPTIONS),
        select("Status", STATUS_OPTIONS),
    ];
    if let Some(genres) = genres {
        let mut values = vec!["Todos".to_owned()];
        values.extend(genres.iter().cloned());
        filters.push(Filter::Select {
            name: "Gênero".to_owned(),
            values,
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        });
    }
    filters
}

#[must_use]
pub(crate) fn url_params(
    changes: &[FilterChange],
    genres: Option<&[String]>,
) -> Vec<(&'static str, String)> {
    let mut params = Vec::new();
    push_option(
        &mut params,
        "sort",
        selected(changes, SORT_POSITION),
        SORT_OPTIONS,
    );
    push_option(
        &mut params,
        "type",
        selected(changes, TYPE_POSITION),
        TYPE_OPTIONS,
    );
    push_option(
        &mut params,
        "status",
        selected(changes, STATUS_POSITION),
        STATUS_OPTIONS,
    );
    if let Some(genres) = genres {
        let state = selected(changes, GENRE_POSITION);
        if let Some(value) = state
            .checked_sub(1)
            .and_then(|index| genres.get(index))
            .filter(|value| !value.is_empty())
        {
            params.push(("genre", value.clone()));
        }
    }
    params
}

fn push_option(
    params: &mut Vec<(&'static str, String)>,
    name: &'static str,
    state: usize,
    options: &[(&str, &str)],
) {
    if let Some((_, value)) = options.get(state).filter(|(_, value)| !value.is_empty()) {
        params.push((name, (*value).to_owned()));
    }
}

fn selected(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}
