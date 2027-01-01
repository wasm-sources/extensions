use ext_common::api::{Filter, FilterChange, SortSelection, TriState};
use url::form_urlencoded::Serializer;

use crate::BASE_URL;

#[derive(Clone)]
pub(crate) struct Genre {
    pub name: String,
    pub id: String,
}

const SEARCH_BY: &[(&str, &str)] = &[
    ("Título", "title"),
    ("Autor", "author"),
    ("Compañía", "company"),
];
const SORT: &[(&str, &str)] = &[
    ("Me gusta", "likes_count"),
    ("Alfabético", "alphabetically"),
    ("Puntuación", "score"),
    ("Creación", "creation"),
    ("Fecha estreno", "release_date"),
    ("Núm. capítulos", "num_chapters"),
];
const TYPES: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Webtoon", "webtoon"),
    ("Novela", "novel"),
    ("Comic", "comic"),
    ("One shot", "one_shot"),
    ("Doujinshi", "doujinshi"),
    ("OEL", "oel"),
];
const DEMOGRAPHY: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Josei", "josei"),
    ("Kodomo", "kodomo"),
];
const STATUS: &[(&str, &str)] = &[
    ("Ver todo", ""),
    ("En emisión", "ongoing"),
    ("Completado", "completed"),
    ("Finalizado", "ended"),
    ("En pausa", "hiatus"),
    ("Cancelado", "cancelled"),
];

const SEARCH_BY_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;
const TYPE_POSITION: i32 = 2;
const DEMOGRAPHY_POSITION: i32 = 3;
const STATUS_POSITION: i32 = 4;
const GENRE_POSITION: i32 = 5;

const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";

fn labels(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: labels(options),
        default: 0,
    }
}

pub(crate) fn build(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
        select("Buscar por", SEARCH_BY),
        Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: labels(SORT),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        select("Tipo", TYPES),
        select("Demografía", DEMOGRAPHY),
        select("Estado", STATUS),
    ];
    match genres {
        Some(items) if !items.is_empty() => filters.push(Filter::Group {
            name: "Géneros".to_owned(),
            filters: items
                .iter()
                .map(|genre| Filter::TriState {
                    name: genre.name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        }),
        _ => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ]),
    }
    filters
}

fn select_part(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &'static str)],
) -> &'static str {
    let index = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

fn sort_part(changes: &[FilterChange]) -> (&'static str, bool) {
    let sort = changes
        .iter()
        .rev()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state);
    let index = sort
        .and_then(|state| usize::try_from(state.index).ok())
        .unwrap_or(0);
    let value = SORT
        .get(index)
        .or_else(|| SORT.first())
        .map_or("likes_count", |(_, value)| *value);
    (value, sort.is_some_and(|state| state.ascending))
}

fn genre_state(changes: &[FilterChange], index: usize) -> Option<TriState> {
    changes
        .iter()
        .rev()
        .filter(|change| change.position == GENRE_POSITION)
        .filter_map(|change| change.group_change.as_deref())
        .find(|child| usize::try_from(child.position) == Ok(index))
        .and_then(|child| child.tri_state)
}

fn genre_ids<'a>(changes: &[FilterChange], genres: &'a [Genre], wanted: TriState) -> Vec<&'a str> {
    genres
        .iter()
        .enumerate()
        .filter(|(index, _)| genre_state(changes, *index) == Some(wanted))
        .map(|(_, genre)| genre.id.as_str())
        .collect()
}

pub(crate) fn search_url(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    genres: &[Genre],
) -> String {
    let (sort, ascending) = sort_part(changes);
    let mut params = Serializer::new(String::new());
    params
        .append_pair("title", query.trim())
        .append_pair("_pg", "1")
        .append_pair(
            "filter_by",
            select_part(changes, SEARCH_BY_POSITION, SEARCH_BY),
        )
        .append_pair("order_item", sort)
        .append_pair("order_dir", if ascending { "asc" } else { "desc" })
        .append_pair("type", select_part(changes, TYPE_POSITION, TYPES))
        .append_pair(
            "demography",
            select_part(changes, DEMOGRAPHY_POSITION, DEMOGRAPHY),
        )
        .append_pair("status", select_part(changes, STATUS_POSITION, STATUS));
    for id in genre_ids(changes, genres, TriState::Include) {
        params.append_pair("genders[]", id);
    }
    for id in genre_ids(changes, genres, TriState::Exclude) {
        params.append_pair("exclude_genders[]", id);
    }
    params.append_pair("page", &page.to_string());
    format!(
        "{BASE_URL}/biblioteca?{}",
        params.finish().replace('+', "%20")
    )
}
