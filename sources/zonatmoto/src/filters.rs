use crate::labels::{DEMOGRAPHIES, GENRES, STATUSES, TYPES};
use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

const SORTS: &[(&str, &str)] = &[
    ("Actualizado recientemente", "last_chapter_date"),
    ("Agregado recientemente", "manga_id"),
    ("Nombre", "title"),
    ("Puntuación", "score"),
    ("Capítulos", "total_chapters"),
    ("Total de imágenes", "total_images"),
    ("Año de inicio", "year_start"),
    ("Año de fin", "year_end"),
];

type Terms = &'static [(i32, &'static str)];

const GROUPS: &[(&str, &str, Terms)] = &[
    ("Géneros", "genres[]", GENRES),
    ("Tipo", "type[]", TYPES),
    ("Demografía", "demography[]", DEMOGRAPHIES),
    ("Estado", "status[]", STATUSES),
];

fn groups(terms: Terms) -> impl Iterator<Item = Terms> {
    terms.chunk_by(|a, b| a.1 == b.1)
}

pub(crate) fn filters() -> Vec<Filter> {
    let mut list = vec![Filter::Sort {
        name: "Ordenar por".to_owned(),
        values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: Some(SortSelection {
            index: 0,
            ascending: false,
        }),
    }];
    for &(name, _, terms) in GROUPS {
        list.push(Filter::Group {
            name: name.to_owned(),
            filters: groups(terms)
                .filter_map(|ids| ids.first())
                .map(|(_, label)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        });
    }
    list.push(Filter::TriState {
        name: "Erótico".to_owned(),
        default: TriState::Ignore,
    });
    list
}

pub(crate) fn params(
    page: i32,
    query: &str,
    changes: &[FilterChange],
) -> Vec<(&'static str, String)> {
    let sort = changes
        .iter()
        .rev()
        .find(|c| c.position == 0)
        .and_then(|c| c.sort_state);
    let key = sort
        .and_then(|s| usize::try_from(s.index).ok())
        .and_then(|i| SORTS.get(i))
        .map_or("last_chapter_date", |s| s.1);
    let order = if sort.is_some_and(|s| s.ascending) {
        "asc"
    } else {
        "desc"
    };
    let mut params = vec![
        ("page", page.to_string()),
        ("postsPerPage", "30".to_owned()),
        ("search", query.to_owned()),
        ("orderBy", key.to_owned()),
        ("order", order.to_owned()),
    ];
    for (position, &(_, parameter, terms)) in (1..).zip(GROUPS) {
        for (index, ids) in (0..).zip(groups(terms)) {
            let checked = changes
                .iter()
                .rev()
                .filter(|c| c.position == position)
                .filter_map(|c| c.group_change.as_deref())
                .find(|c| c.position == index)
                .and_then(|c| c.check_box_state);
            if checked == Some(true) {
                params.extend(ids.iter().map(|(id, _)| (parameter, id.to_string())));
            }
        }
    }
    match changes
        .iter()
        .rev()
        .find(|c| c.position == 5)
        .and_then(|c| c.tri_state)
    {
        Some(TriState::Include) => params.push(("erotic", "1".to_owned())),
        Some(TriState::Exclude) => params.push(("erotic", "0".to_owned())),
        Some(TriState::Ignore) | None => {}
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_terms_include_all_ids() {
        let changes = [
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 4,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 5,
                tri_state: Some(TriState::Exclude),
                ..FilterChange::default()
            },
        ];
        let values = params(1, "", &changes);
        assert_eq!(
            values.get(5..),
            Some(
                [
                    ("type[]", "214".to_owned()),
                    ("type[]", "12920".to_owned()),
                    ("erotic", "0".to_owned())
                ]
                .as_slice()
            )
        );
    }
}
