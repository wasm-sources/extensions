use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const SORTS: &[&str] = &["Popularidad", "Actualización", "Nombre", "Valoración"];
pub(crate) const STATUSES: &[&str] = &[
    "Todos",
    "En emisión",
    "En pausa",
    "Abandonado",
    "Finalizado",
    "Cancelado",
];
const STATUS_VALUES: &[Option<i32>] = &[None, Some(1), Some(2), Some(3), Some(4), Some(5)];
pub(crate) const TYPES: &[&str] = &[
    "Todos",
    "Manhwa +19",
    "+19 Sin Censura",
    "Manhwa",
    "Manhwa BL",
    "BL Sin Censura",
    "Manga",
    "Webtoon",
    "Manhua",
    "Novela",
    "Novela visual",
];

pub(crate) const GENRES: &[&str] = &[
    "Accion",
    "Adulto",
    "Animación",
    "Apocaliptico",
    "Artes Marciales",
    "Aventura",
    "Bestias",
    "Boys Love",
    "Ciberpunk",
    "Ciencia Ficción",
    "Comedia",
    "Crimen",
    "Demonios",
    "Deporte",
    "Dragones",
    "Drama",
    "Ecchi",
    "Extranjero",
    "Familia",
    "Fantasia",
    "Fantasmas",
    "Género Bender",
    "Girls Love",
    "Gore",
    "Guerra",
    "Harem",
    "Historia",
    "Horror",
    "Isekai",
    "Magia",
    "Mazmorra",
    "Mecha",
    "Militar",
    "Misterio",
    "Musica",
    "Niños",
    "Oeste",
    "Parodia",
    "Policiaco",
    "Psicológico",
    "Realidad",
    "Realidad Virtual",
    "Recuentos de la vida",
    "Reencarnación",
    "Regresión",
    "Romance",
    "Samurái",
    "Sistemas",
    "Smut",
    "Supernatural",
    "Superpoderes",
    "Supervivencia",
    "Telenovela",
    "Thriller",
    "Tragedia",
    "Transmigración",
    "Vampiros",
    "Venganza",
    "Vida Escolar",
    "Video Juegos",
    "Villana",
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|value| (*value).to_owned()).collect(),
            default: Some(ext_common::api::SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Select {
            name: "Estado".to_owned(),
            values: STATUSES.iter().map(|value| (*value).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Tipo".to_owned(),
            values: TYPES.iter().map(|value| (*value).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Géneros".to_owned(),
            filters: GENRES
                .iter()
                .map(|genre| Filter::TriState {
                    name: (*genre).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ]
}

pub(crate) fn selected_status(changes: &[FilterChange]) -> Option<i32> {
    let state = select_state(changes, 1);
    STATUS_VALUES.get(state).copied().flatten()
}

pub(crate) fn selected_type(changes: &[FilterChange]) -> Option<&'static str> {
    let state = select_state(changes, 2);
    if state == 0 {
        return None;
    }
    TYPES.get(state).copied()
}

pub(crate) fn sort_selection(changes: &[FilterChange]) -> (usize, bool) {
    changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .map_or((0, false), |sort| {
            let index = usize::try_from(sort.index).unwrap_or(0);
            (index, sort.ascending)
        })
}

pub(crate) fn genre_selection(changes: &[FilterChange]) -> (Vec<String>, Vec<String>) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for change in changes {
        if change.position != 4 {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Ok(position) = usize::try_from(inner.position) else {
            continue;
        };
        let Some(name) = GENRES.get(position) else {
            continue;
        };
        match inner.tri_state {
            Some(TriState::Include) => included.push(name.to_lowercase()),
            Some(TriState::Exclude) => excluded.push(name.to_lowercase()),
            _ => {}
        }
    }
    (included, excluded)
}

fn select_state(changes: &[FilterChange], position: usize) -> usize {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_list_matches_the_original() {
        let list = filter_list();
        assert_eq!(list.len(), 5);
        match list.get(4).unwrap() {
            Filter::Group { name, filters } => {
                assert_eq!(name, "Géneros");
                assert_eq!(filters.len(), GENRES.len());
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. } => panic!("expected a group"),
        }
    }

    #[test]
    fn status_values_map_select_states() {
        let select = |index: i32| FilterChange {
            position: 1,
            select_state: Some(index),
            ..FilterChange::default()
        };
        assert_eq!(selected_status(&[select(0)]), None);
        assert_eq!(selected_status(&[select(1)]), Some(1));
        assert_eq!(selected_status(&[select(5)]), Some(5));
    }

    #[test]
    fn type_names_skip_the_first_option() {
        let select = |index: i32| FilterChange {
            position: 2,
            select_state: Some(index),
            ..FilterChange::default()
        };
        assert_eq!(selected_type(&[select(0)]), None);
        assert_eq!(selected_type(&[select(5)]), Some("BL Sin Censura"));
    }
}
