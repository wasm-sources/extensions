use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Acción", "2"),
    ("Animación", "6198"),
    ("Apocalíptico", "861"),
    ("Artes Marciales", "26"),
    ("Aventura", "3"),
    ("Boys Love", "103"),
    ("Ciberpunk", "356"),
    ("Ciencia Ficción", "21"),
    ("Comedia", "4"),
    ("Crimen", "41"),
    ("Demonios", "88"),
    ("Deporte", "37"),
    ("Drama", "15"),
    ("Ecchi", "32"),
    ("Extranjero", "1168"),
    ("Familia", "1027"),
    ("Fantasia", "5"),
    ("Girls Love", "22"),
    ("Gore", "181"),
    ("Guerra", "1109"),
    ("Género Bender", "183"),
    ("Harem", "8"),
    ("Historia", "81"),
    ("Horror", "82"),
    ("Magia", "6"),
    ("Mecha", "144"),
    ("Militar", "342"),
    ("Misterio", "40"),
    ("Musica", "403"),
    ("Niños", "219"),
    ("Oeste", "141"),
    ("Parodia", "820"),
    ("Policiaco", "111"),
    ("Psicológico", "36"),
    ("Realidad", "147"),
    ("Realidad Virtual", "27"),
    ("Recuentos de la vida", "33"),
    ("Reencarnación", "60"),
    ("Romance", "16"),
    ("Samurái", "99"),
    ("Sobrenatural", "7"),
    ("Superpoderes", "116"),
    ("Supervivencia", "112"),
    ("Telenovela", "470"),
    ("Thriller", "49"),
    ("Tragedia", "46"),
    ("Traps", "1464"),
    ("Vampiros", "345"),
    ("Vida Escolar", "23"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Publicándose", "12"),
    ("Finalizado", "19"),
    ("Pausado", "174"),
    ("Cancelado", "198"),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Doujinshi", "207"),
    ("Manga", "14"),
    ("Manhua", "31"),
    ("Manhwa", "87"),
    ("Novela", "214"),
    ("OEL", "976"),
    ("One shot", "12312"),
];

pub(crate) const GENRE_POSITION: usize = 0;
pub(crate) const TYPE_POSITION: usize = 1;
pub(crate) const STATUS_POSITION: usize = 2;

fn group(name: &str, table: &[(&str, &str)]) -> Filter {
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
        group("Géneros", GENRES),
        group("Tipo", TYPES),
        group("Estado", STATUSES),
    ]
}

#[must_use]
pub(crate) fn checked(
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

    fn group_change(position: i32, child: i32, checked: bool) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn only_checked_children_are_collected_in_order() {
        let changes = vec![
            group_change(0, 2, true),
            group_change(0, 0, true),
            group_change(0, 1, false),
        ];
        assert_eq!(checked(&changes, GENRE_POSITION, GENRES), vec!["2", "861"]);
        assert_eq!(checked(&changes, TYPE_POSITION, TYPES), Vec::<&str>::new());
    }

    #[test]
    fn the_filter_list_mirrors_the_original_groups() {
        let list = filters();
        assert_eq!(list.len(), 3);
        assert!(
            matches!(list.first().unwrap(), Filter::Group { name, filters } if name == "Géneros" && filters.len() == GENRES.len())
        );
        assert!(
            matches!(list.get(2).unwrap(), Filter::Group { name, filters } if name == "Estado" && filters.len() == STATUSES.len())
        );
    }
}
