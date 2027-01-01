use ext_common::api::{Filter, FilterChange};

pub(crate) const SORT_POSITION: usize = 0;

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Más seguidos", "follows"),
    ("Relevancia", "relevance"),
    ("Mejor valorados", "rating"),
    ("Más recientes", "newest"),
    ("Más capítulos", "chapters"),
    ("A-Z", "az"),
];

const ORIGINS: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Shounen", "shounen"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
    ("Shoujo", "shoujo"),
];

const STATUSES: &[(&str, &str)] = &[
    ("En curso", "ongoing"),
    ("Finalizado", "completed"),
    ("En pausa", "hiatus"),
    ("Cancelado", "cancelled"),
];

const GENRES: &[(&str, &str)] = &[
    ("Acción", "1"),
    ("Aventura", "2"),
    ("Boys' Love", "15"),
    ("Ciencia Ficción", "4"),
    ("Comedia", "5"),
    ("Crimen", "16"),
    ("Deportes", "17"),
    ("Drama", "6"),
    ("Fantasía", "7"),
    ("Girls' Love", "18"),
    ("Histórico", "19"),
    ("Horror", "8"),
    ("Misterio", "9"),
    ("Psicológico", "11"),
    ("Romance", "12"),
    ("Slice of Life", "13"),
    ("Thriller", "14"),
    ("Tragedia", "21"),
    ("Wuxia", "22"),
];

const THEMES: &[(&str, &str)] = &[
    ("Academia", "23"),
    ("Acoso escolar", "42"),
    ("Apocalíptico", "43"),
    ("Artes marciales", "24"),
    ("Cazador", "25"),
    ("Cocina", "45"),
    ("De débil a fuerte", "46"),
    ("Delincuente juvenil", "47"),
    ("Demonio", "27"),
    ("Escolar", "28"),
    ("Guerra", "48"),
    ("Harem", "29"),
    ("Isekai", "30"),
    ("Juego mortal", "50"),
    ("Mafia", "51"),
    ("Magia", "31"),
    ("Maldición", "52"),
    ("Matrimonio concertado", "53"),
    ("Mazmorra", "32"),
    ("Mecha", "54"),
    ("Medieval", "55"),
    ("Militar", "56"),
    ("Monstruo", "57"),
    ("Nobleza", "33"),
    ("Protagonista femenina", "59"),
    ("Reencarnación", "34"),
    ("Regresión", "35"),
    ("Samurái", "61"),
    ("Sistema", "36"),
    ("Superpoderes", "37"),
    ("Supervivencia", "38"),
    ("Torre", "62"),
    ("Triángulo amoroso", "63"),
    ("Venganza", "40"),
    ("Viaje en el tiempo", "64"),
    ("Villana", "41"),
    ("Zombi", "65"),
];

const FORMATS: &[(&str, &str)] = &[
    ("Formato vertical", "73"),
    ("A todo color", "75"),
    ("Coloreado oficial", "76"),
    ("Adaptación de novela", "81"),
];

pub(crate) type Facet = (usize, &'static str, &'static [(&'static str, &'static str)]);

pub(crate) const FACETS: &[Facet] = &[
    (2, "origins", ORIGINS),
    (3, "demo", DEMOGRAPHICS),
    (4, "status", STATUSES),
    (5, "genres", GENRES),
    (6, "genres", THEMES),
    (7, "genres", FORMATS),
];

fn check_group(name: &str, table: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: table
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Header {
            name: "Dentro de cada grupo, basta con uno de los valores marcados".to_owned(),
        },
        check_group("Origen", ORIGINS),
        check_group("Demografía", DEMOGRAPHICS),
        check_group("Estado", STATUSES),
        check_group("Género", GENRES),
        check_group("Tema", THEMES),
        check_group("Formato", FORMATS),
    ]
}

#[must_use]
pub(crate) fn sort_value(changes: &[FilterChange]) -> &'static str {
    let index = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(SORT_POSITION))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    SORTS.get(index).map_or("follows", |(_, value)| value)
}

#[must_use]
pub(crate) fn checked_values(
    changes: &[FilterChange],
    position: usize,
    table: &'static [(&'static str, &'static str)],
) -> Vec<&'static str> {
    let mut values: Vec<(usize, &'static str)> = Vec::new();
    for change in changes {
        if usize::try_from(change.position).ok() != Some(position) {
            continue;
        }
        let Some(child) = change.group_change.as_deref() else {
            continue;
        };
        if child.check_box_state != Some(true) {
            continue;
        }
        let Ok(index) = usize::try_from(child.position) else {
            continue;
        };
        if let Some((_, value)) = table.get(index) {
            values.push((index, value));
        }
    }
    values.sort_by_key(|(index, _)| *index);
    values.dedup_by_key(|(index, _)| *index);
    values.into_iter().map(|(_, value)| value).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(state: i32) -> FilterChange {
        FilterChange {
            position: 0,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    fn check(position: i32, child: i32) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn sort_defaults_to_follows() {
        assert_eq!(sort_value(&[]), "follows");
        assert_eq!(sort_value(&[select(3)]), "newest");
        assert_eq!(sort_value(&[select(99)]), "follows");
    }

    #[test]
    fn checked_facets_keep_the_table_order() {
        let changes = [check(2, 2), check(2, 0)];
        assert_eq!(
            checked_values(&changes, 2, ORIGINS),
            vec!["manga", "manhua"]
        );
        assert_eq!(checked_values(&[], 2, ORIGINS), Vec::<&str>::new());
    }

    #[test]
    fn the_filter_list_lists_every_facet() {
        let list = filters();
        assert_eq!(list.len(), 2 + FACETS.len());
        assert!(
            matches!(list.first().unwrap(), Filter::Select { values, .. } if values.len() == SORTS.len())
        );
        assert!(
            matches!(list.get(2).unwrap(), Filter::Group { name, filters } if name == "Origen" && filters.len() == ORIGINS.len())
        );
    }
}
