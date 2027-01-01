use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("+18", "+18"),
    ("Acción", "Acción"),
    ("Artes marciales", "Artes marciales"),
    ("Aventura", "Aventura"),
    ("Comedia", "Comedia"),
    ("Drama", "Drama"),
    ("Fantasía", "Fantasía"),
    ("Horror", "Horror"),
    ("Josei", "josei"),
    ("Magia", "Magia"),
    ("Misterio", "Misterio"),
    ("Recuentos de la vida", "Recuentos de la vida"),
    ("Romance", "Romance"),
    ("Seinen", "Seinen"),
    ("Shonen", "Shonen"),
    ("Supervivencia", "Supervivencia"),
    ("Thriller", "Thriller"),
    ("Venganza", "Venganza"),
    ("Vida escolar", "Vida escolar"),
    ("Yuri", "Yuri"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("En emisión", "emision"),
    ("Finalizado", "finalizado"),
    ("Hiatus", "hiatus"),
    ("Pausado", "pausado"),
    ("Cancelado", "cancelado"),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Novela", "novela"),
];

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Más recientes", "actualizado"),
    ("Más populares", "vistas"),
    ("Mejor valorados", "votos"),
    ("A-Z", "az"),
    ("Z-A", "za"),
    ("Recién agregados", "nuevo"),
];

pub(crate) const GENRE_GROUP: usize = 0;
pub(crate) const STATUS_GROUP: usize = 1;
pub(crate) const TYPE_GROUP: usize = 2;
pub(crate) const SORT_FILTER: usize = 4;

fn checkbox_group(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        checkbox_group("Géneros", GENRES),
        checkbox_group("Estado", STATUSES),
        checkbox_group("Tipo", TYPES),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 1,
        },
    ]
}

pub(crate) fn selected_values(
    changes: &[FilterChange],
    group: usize,
    values: &[(&str, &str)],
) -> Vec<String> {
    let mut selected = Vec::new();
    for change in changes {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if usize::try_from(change.position) != Ok(group) || inner.check_box_state != Some(true) {
            continue;
        }
        let Ok(position) = usize::try_from(inner.position) else {
            continue;
        };
        if let Some((_, value)) = values.get(position)
            && !selected.iter().any(|seen| seen == value)
        {
            selected.push((*value).to_owned());
        }
    }
    selected
}

pub(crate) fn sort_value(changes: &[FilterChange]) -> &'static str {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position) == Ok(SORT_FILTER))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(1);
    SORTS.get(state).map_or("vistas", |(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_selected_check_boxes_and_sort() {
        let changes = [
            FilterChange {
                position: 0,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                select_state: Some(3),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            selected_values(&changes, GENRE_GROUP, GENRES),
            vec!["Acción".to_owned()]
        );
        assert_eq!(
            selected_values(&changes, STATUS_GROUP, STATUSES),
            Vec::<String>::new()
        );
        assert_eq!(sort_value(&changes), "az");
        assert_eq!(sort_value(&[]), "vistas");
    }
}
