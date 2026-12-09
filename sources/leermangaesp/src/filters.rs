use ext_common::api::{Filter, FilterChange};

pub const GENRES: [&str; 65] = [
    "Acción",
    "Animación",
    "Apocalíptico",
    "Artes marciales",
    "Automóviles",
    "Aventura",
    "Boys Love",
    "Ciberpunk",
    "Ciencia Ficción",
    "Comedia",
    "Crimen",
    "Demonios",
    "Deporte",
    "Deportes",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Espacio exterior",
    "Extranjero",
    "Familia",
    "Fantasía",
    "Género Bender",
    "Girls Love",
    "Gore",
    "Guerra",
    "Harem",
    "Historia",
    "Histórico",
    "Horror",
    "Isekai",
    "Josei",
    "Juegos",
    "Locura",
    "Magia",
    "Mecha",
    "Militar",
    "Misterio",
    "Música",
    "Niños",
    "Oeste",
    "Parodia",
    "Policía",
    "Policiaco",
    "Psicológico",
    "Realidad",
    "Realidad Virtual",
    "Recuentos de la vida",
    "Reencarnación",
    "Romance",
    "Samurai",
    "Seinen",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Sobrenatural",
    "Superpoderes",
    "Supervivencia",
    "Suspenso",
    "Telenovela",
    "Terror",
    "Thriller",
    "Tragedia",
    "Traps",
    "Vampiros",
    "Vida escolar",
];

pub const TYPES: [(&str, &str); 5] = [
    ("Todos", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Novela", "Novela"),
];

pub const TYPE_POSITION: i32 = 0;
pub const GENRE_POSITION: i32 = 1;

#[must_use]
pub fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Tipo".to_owned(),
            values: TYPES.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Group {
            name: "Géneros".to_owned(),
            filters: GENRES
                .iter()
                .map(|name| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

#[must_use]
pub fn selected_type(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == TYPE_POSITION)?
        .select_state?;
    let index = usize::try_from(state).ok()?;
    TYPES.get(index).map(|(_, value)| *value)
}

#[must_use]
pub fn selected_genres(changes: &[FilterChange]) -> Vec<&'static str> {
    let mut states = [false; GENRES.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
    {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(position) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(position)
        {
            *slot = checked;
        }
    }
    GENRES
        .iter()
        .zip(states)
        .filter_map(|(genre, checked)| checked.then_some(*genre))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_change(inner: FilterChange) -> FilterChange {
        FilterChange {
            position: GENRE_POSITION,
            group_change: Some(Box::new(inner)),
            ..FilterChange::default()
        }
    }

    #[test]
    fn the_filter_list_is_a_type_select_above_the_genre_group() {
        let filters = filters();
        assert!(matches!(
            filters.first(),
            Some(Filter::Select { name, values, default: 0 }) if name == "Tipo" && values.len() == 5
        ));
        assert!(matches!(
            filters.get(1),
            Some(Filter::Group { name, filters }) if name == "Géneros" && filters.len() == GENRES.len()
        ));
    }

    #[test]
    fn selected_genres_follow_the_group_changes() {
        let changes = vec![
            group_change(FilterChange {
                position: 2,
                check_box_state: Some(true),
                ..FilterChange::default()
            }),
            group_change(FilterChange {
                position: 0,
                check_box_state: Some(false),
                ..FilterChange::default()
            }),
        ];
        assert_eq!(selected_genres(&changes), vec!["Apocalíptico"]);
        let none_selected: Vec<&str> = selected_genres(&[]);
        assert_eq!(none_selected, [] as [&str; 0]);
    }

    #[test]
    fn the_selected_type_maps_to_its_uri_part() {
        let change = |state| {
            vec![FilterChange {
                position: TYPE_POSITION,
                select_state: Some(state),
                ..FilterChange::default()
            }]
        };
        assert_eq!(selected_type(&change(0)), Some(""));
        assert_eq!(selected_type(&change(2)), Some("Manhwa"));
        assert_eq!(selected_type(&change(9)), None);
        assert_eq!(selected_type(&[]), None);
    }
}
