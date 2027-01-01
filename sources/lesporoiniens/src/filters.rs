use ext_common::api::{Filter, FilterChange};

use crate::dto::TagDto;

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Dernières sorties", "latest"),
    ("Titre", "title"),
    ("Mieux notées", "rating"),
    ("Populaires", "popular"),
    ("Cette semaine", "weekly"),
];

pub(crate) const CATEGORIES: &[(&str, &str)] = &[
    ("Toutes", ""),
    ("Shonen", "shonen"),
    ("Seinen", "seinen"),
    ("Shojo", "shojo"),
    ("Josei", "josei"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Tous", ""),
    ("En cours", "en_cours"),
    ("Terminé", "termine"),
    ("Abandonné", "abandonne"),
    ("En pause", "en_pause"),
    ("À venir", "a_venir"),
];

pub(crate) fn filter_list(tags: Option<&[TagDto]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Trier par".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Catégorie".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Statut".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ];
    if let Some(tags) = tags {
        filters.push(Filter::Group {
            name: "Tags".to_owned(),
            filters: tags
                .iter()
                .map(|tag| Filter::CheckBox {
                    name: tag.name.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    filters
}

pub(crate) fn query_params(
    filters: &[FilterChange],
    tags: Option<&[TagDto]>,
) -> Vec<(String, String)> {
    let mut sort = "latest".to_owned();
    let mut category = String::new();
    let mut status = String::new();
    let mut selected_tags = Vec::new();

    for change in filters {
        match change.position {
            0 => {
                if let Some(index) = change.select_state.and_then(|i| usize::try_from(i).ok())
                    && let Some((_, value)) = SORTS.get(index)
                {
                    (*value).clone_into(&mut sort);
                }
            }
            1 => {
                if let Some(index) = change.select_state.and_then(|i| usize::try_from(i).ok())
                    && let Some((_, value)) = CATEGORIES.get(index)
                {
                    (*value).clone_into(&mut category);
                }
            }
            2 => {
                if let Some(index) = change.select_state.and_then(|i| usize::try_from(i).ok())
                    && let Some((_, value)) = STATUSES.get(index)
                {
                    (*value).clone_into(&mut status);
                }
            }
            3 => {
                if let Some(inner) = change.group_change.as_deref()
                    && inner.check_box_state == Some(true)
                    && let Some(idx) = usize::try_from(inner.position).ok()
                    && let Some(tag) = tags.and_then(|list| list.get(idx))
                {
                    selected_tags.push(tag.name.clone());
                }
            }
            _ => {}
        }
    }

    let mut params = vec![
        ("sort".to_owned(), sort),
        ("category".to_owned(), category),
        ("status".to_owned(), status),
    ];
    if tags.is_some() {
        params.push(("tags".to_owned(), selected_tags.join(",")));
    }
    params
}
