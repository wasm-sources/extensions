use ext_common::api::{Filter, FilterChange};

use crate::dto::{FilterData, NamedId};

pub(crate) const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";
pub(crate) const TYPE_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;
pub(crate) const NSFW_POSITION: i32 = 2;
const GENRE_POSITION: i32 = 4;

pub(crate) const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Qualquer", ""),
    ("Mangá", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
    ("Novel", "NOVEL"),
];
pub(crate) const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Qualquer", ""),
    ("Em andamento", "ONGOING"),
    ("Completo", "COMPLETE"),
    ("Hiato", "HIATUS"),
    ("Cancelado", "CANCELLED"),
];
pub(crate) const NSFW_OPTIONS: &[(&str, &str)] =
    &[("Qualquer", ""), ("Ocultar", "false"), ("Mostrar", "true")];

pub(crate) fn build(data: Option<&FilterData>) -> Vec<Filter> {
    let mut filters = vec![
        select("Tipo", TYPE_OPTIONS),
        select("Status", STATUS_OPTIONS),
        select("NSFW", NSFW_OPTIONS),
        separator(),
    ];
    if let Some(data) = data {
        if !data.genres.is_empty() {
            filters.push(group("Gêneros", &data.genres));
        }
        if !data.tags.is_empty() {
            filters.push(separator());
            filters.push(group("Tags", &data.tags));
        }
    } else {
        filters.push(separator());
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

pub(crate) fn selected_part(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &'static str)],
) -> &'static str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, part)| *part)
}

pub(crate) fn selected_ids(
    changes: &[FilterChange],
    data: &FilterData,
) -> (Option<String>, Option<String>) {
    let genres = checked_ids(changes, GENRE_POSITION, &data.genres);
    let tag_position = if data.genres.is_empty() { 5 } else { 6 };
    let tags = checked_ids(changes, tag_position, &data.tags);
    (genres, tags)
}

fn checked_ids(changes: &[FilterChange], position: i32, items: &[NamedId]) -> Option<String> {
    let mut checked = vec![false; items.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let (Some(value), Ok(index)) = (inner.check_box_state, usize::try_from(inner.position))
        else {
            continue;
        };
        if let Some(slot) = checked.get_mut(index) {
            *slot = value;
        }
    }
    let ids: Vec<String> = items
        .iter()
        .zip(checked)
        .filter(|(_, checked)| *checked)
        .map(|(item, _)| item.id.to_string())
        .collect();
    (!ids.is_empty()).then(|| ids.join(","))
}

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

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

fn group(name: &str, items: &[NamedId]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: items
            .iter()
            .map(|item| Filter::CheckBox {
                name: item.name.clone(),
                default: false,
            })
            .collect(),
    }
}
