use ext_common::api::{Filter, FilterChange};
const TYPES: &[&str] = &[
    "Manga",
    "Manhwa",
    "Manhua",
    "Comics",
    "BD",
    "Global-Manga",
    "Novel",
    "Artbook",
    "Guidebook",
    "Anime-Comics",
    "Fanfiction",
];
const GENRES: &[&str] = &[
    "Fantastique",
    "Action",
    "Aventure",
    "Drame",
    "Romance",
    "Comédie",
    "Science-Fiction",
    "Slice of Life",
    "Fantasy",
    "School-Life",
    "Surnaturel",
    "Historique",
    "Mystère",
    "Thriller",
    "Horreur",
    "Psychologique",
    "Mature",
    "Tragique",
    "Ecchi",
    "Histoires courtes",
    "Polar",
    "Erotique",
    "Sport",
    "Biographique",
    "Shônen-aï",
    "Shôjo-aï",
    "Isekai",
    "Nekketsu",
    "Documentaire",
    "Yonkoma",
];
const SORTS: &[(&str, &str)] = &[
    ("Tendance", "tendance"),
    ("Nouveautés", "nouveautes"),
    ("Populaire", "populaire"),
    ("Note", "note"),
    ("A-Z", "az"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Tous", ""),
    ("En cours", "En Cours"),
    ("Terminé", "Terminé"),
    ("En pause", "En Pause"),
    ("Abandonné", "Abandonné"),
];

pub(crate) fn list() -> Vec<Filter> {
    let select = |name: &str, options: &[(&str, &str)], default| Filter::Select {
        name: name.into(),
        values: options.iter().map(|(s, _)| (*s).into()).collect(),
        default,
    };
    let group = |name: &str, options: &[&str]| Filter::Group {
        name: name.into(),
        filters: options
            .iter()
            .map(|s| Filter::CheckBox {
                name: (*s).into(),
                default: false,
            })
            .collect(),
    };
    vec![
        select("Trier par", SORTS, 2),
        select("Statut", STATUSES, 0),
        group("Type", TYPES),
        group("Genres", GENRES),
    ]
}

pub(crate) fn catalogue(
    base: &str,
    page: i32,
    query: &str,
    changes: &[FilterChange],
    sort: usize,
) -> String {
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    if !query.trim().is_empty() {
        params.append_pair("q", query.trim());
    }
    for (position, key, values, default) in [(0, "sort", SORTS, sort), (1, "status", STATUSES, 0)] {
        let state = changes
            .iter()
            .rev()
            .find(|c| c.position == position)
            .and_then(|c| c.select_state)
            .and_then(|i| usize::try_from(i).ok());
        let value = state
            .and_then(|i| values.get(i))
            .or_else(|| values.get(default))
            .map_or("", |pair| pair.1);
        if !value.is_empty() {
            params.append_pair(key, value);
        }
    }
    for (position, key, values) in [(2, "type", TYPES), (3, "genre", GENRES)] {
        for (index, value) in values.iter().enumerate() {
            let checked = changes
                .iter()
                .rev()
                .filter(|c| c.position == position)
                .filter_map(|c| c.group_change.as_deref())
                .find(|c| usize::try_from(c.position) == Ok(index))
                .and_then(|c| c.check_box_state);
            if checked == Some(true) {
                params.append_pair(key, value);
            }
        }
    }
    if page > 1 {
        params.append_pair("page", &page.to_string());
    }
    format!("{base}/catalogue?{}", params.finish().replace('+', "%20"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_preserve_option_order_and_encode_spaces() {
        let change = |position| FilterChange {
            position,
            text_state: None,
            check_box_state: None,
            tri_state: None,
            select_state: None,
            sort_state: None,
            group_change: None,
        };
        let checked = |position, index, state| FilterChange {
            group_change: Some(Box::new(FilterChange {
                check_box_state: Some(state),
                ..change(index)
            })),
            ..change(position)
        };
        let filters = [
            FilterChange {
                select_state: Some(1),
                ..change(1)
            },
            checked(3, 7, true),
            checked(2, 1, true),
            checked(3, 5, true),
            checked(3, 2, true),
            checked(3, 2, false),
        ];
        assert_eq!(
            catalogue("https://japscan.st", 2, " love + ", &filters, 2),
            "https://japscan.st/catalogue?q=love%20%2B&sort=populaire&status=En%20Cours&type=Manhwa&genre=Com%C3%A9die&genre=Slice%20of%20Life&page=2"
        );
    }
}
