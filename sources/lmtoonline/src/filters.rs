use ext_common::api::{Filter, FilterChange};
use url::Url;

const GENRES: &[&str] = &[
    "Acción",
    "Artes Marciales",
    "Aventuras",
    "Carreras",
    "Ciencia Ficción",
    "Comedia",
    "Demencia",
    "Demonios",
    "Deportes",
    "Drama",
    "Ecchi",
    "Escolares",
    "Gore",
    "Harem",
    "Isekai",
    "Juegos",
    "Magia",
    "Mecha",
    "Militar",
    "Misterio",
    "Música",
    "Parodia",
    "Policía",
    "Psicológico",
    "Recuentos de la vida",
    "Romance",
    "Romcom",
    "Samurai",
    "Sobrenatural",
    "Superpoderes",
    "Suspenso",
    "Terror",
    "Vampiros",
    "Yaoi",
    "Yuri",
];

const STATUSES: &[(&str, &str)] = &[
    ("Todos", "all"),
    ("En emisión", "ongoing"),
    ("Finalizado", "completed"),
    ("Pausado", "paused"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Todos", "all"),
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
];

const TYPES: &[(&str, &str)] = &[
    ("Todos", "all"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("One-shot", "oneshot"),
];

const NSFW_OPTIONS: &[(&str, &str)] =
    &[("Todos", "all"), ("Sin +18", "safe"), ("Solo +18", "adult")];

const ORDERS: &[(&str, &str)] = &[
    ("A-Z", "title"),
    ("Más recientes", "recent"),
    ("Mejor valorados", "rating"),
];

pub fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Group {
            name: "Géneros".to_owned(),
            filters: GENRES
                .iter()
                .map(|&name| Filter::CheckBox {
                    name: name.to_owned(),
                    default: false,
                })
                .collect(),
        },
        select_filter("Estado", STATUSES),
        select_filter("Demografía", DEMOGRAPHICS),
        select_filter("Tipo", TYPES),
        select_filter("+18", NSFW_OPTIONS),
        select_filter("Orden", ORDERS),
    ]
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn selected_value<'a>(
    filters: &[FilterChange],
    position: i32,
    options: &'a [(&str, &str)],
) -> Option<&'a str> {
    let idx = filters
        .iter()
        .find(|change| change.position == position && change.group_change.is_none())
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())?;
    options.get(idx).map(|(_, value)| *value)
}

pub fn apply_query_params(
    url: &mut Url,
    page: i32,
    query: &str,
    filters: &[FilterChange],
    default_sort: &str,
) {
    let mut pairs = url.query_pairs_mut();
    pairs.append_pair("page", &page.to_string());
    let sort = selected_value(filters, 5, ORDERS).unwrap_or(default_sort);
    pairs.append_pair("sort", sort);
    if !query.trim().is_empty() {
        pairs.append_pair("q", query);
    }
    let mut selected_genres = [false; 35];
    for change in filters {
        if change.position == 0
            && let Some(inner) = change.group_change.as_deref()
            && let Ok(idx) = usize::try_from(inner.position)
            && let Some(slot) = selected_genres.get_mut(idx)
            && let Some(state) = inner.check_box_state
        {
            *slot = state;
        }
    }
    for (genre, checked) in GENRES.iter().zip(selected_genres) {
        if checked {
            pairs.append_pair("genre", genre);
        }
    }
    for (pos, param, options) in [
        (1, "status", STATUSES),
        (2, "demographic", DEMOGRAPHICS),
        (3, "type", TYPES),
        (4, "adult", NSFW_OPTIONS),
    ] {
        if let Some(value) = selected_value(filters, pos, options)
            && value != "all"
        {
            pairs.append_pair(param, value);
        }
    }
}
