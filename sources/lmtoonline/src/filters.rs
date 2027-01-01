use ext_common::api::{Filter, FilterChange};

use crate::dto::ScanDto;
use url::Url;

const GENRES: &[&str] = &[
    "Acción",
    "Artes Marciales",
    "Aventuras",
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
    ("Título", "title"),
    ("Recientes", "recent"),
    ("Valoración", "rating"),
];

pub(crate) fn build_filters(scans: Option<&[ScanDto]>) -> Vec<Filter> {
    let mut out = vec![
        select_filter("Ordenar por", ORDERS),
        Filter::CheckBox {
            name: "Invertir orden".to_owned(),
            default: false,
        },
        select_filter("Estado", STATUSES),
        select_filter("Demografía", DEMOGRAPHICS),
        select_filter("Tipo", TYPES),
        select_filter("+18", NSFW_OPTIONS),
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
    ];
    if let Some(scans) = scans {
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: "Al elegir un scan se ignoran los filtros de arriba".to_owned(),
        });
        let mut values = Vec::with_capacity(scans.len() + 1);
        values.push("Todos".to_owned());
        values.extend(scans.iter().map(|scan| scan.name.clone()));
        out.push(Filter::Select {
            name: "Scan".to_owned(),
            values,
            default: 0,
        });
    }
    out
}

pub(crate) fn selected_scan<'a>(filters: &[FilterChange], scans: &'a [ScanDto]) -> Option<&'a str> {
    let idx = filters
        .iter()
        .find(|change| change.position == 9 && change.group_change.is_none())
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())?;
    idx.checked_sub(1)
        .and_then(|scan_idx| scans.get(scan_idx))
        .map(|scan| scan.slug.as_str())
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

pub(crate) fn apply_query_params(
    url: &mut Url,
    page: i32,
    query: &str,
    filters: &[FilterChange],
    default_sort: &str,
) {
    let mut pairs = url.query_pairs_mut();
    if !query.trim().is_empty() {
        pairs.append_pair("q", query);
    }
    let mut selected_genres = [false; GENRES.len()];
    for change in filters {
        if change.position == 6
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
    pairs.append_pair(
        "sort",
        selected_value(filters, 0, ORDERS).unwrap_or(default_sort),
    );
    for (pos, param, options) in [
        (2, "status", STATUSES),
        (3, "demographic", DEMOGRAPHICS),
        (4, "type", TYPES),
        (5, "adult", NSFW_OPTIONS),
    ] {
        if let Some(value) = selected_value(filters, pos, options)
            && value != "all"
        {
            pairs.append_pair(param, value);
        }
    }
    if filters
        .iter()
        .any(|c| c.position == 1 && c.check_box_state == Some(true))
    {
        pairs.append_pair("reverse", "1");
    }
    if page > 1 {
        pairs.append_pair("page", &page.to_string());
    }
}
