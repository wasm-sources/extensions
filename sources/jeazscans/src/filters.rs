use ext_common::api::{Filter, FilterChange};

pub(crate) const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
pub(crate) const LATEST_SORT: &str = "actualizado";
pub(crate) const POPULAR_SORT: &str = "vistas";

const POPULAR_INDEX: usize = 1;
const SORT_POSITION: usize = 0;
const TYPE_POSITION: usize = 1;
const STATUS_POSITION: usize = 2;
const GENRE_POSITION: usize = 3;

const SORT_OPTIONS: [(&str, &str); 7] = [
    ("Actualizados recientemente", "actualizado"),
    ("Más populares", "vistas"),
    ("Mejor valorados", "votos"),
    ("Nuevas incorporaciones", "nuevo"),
    ("Más antiguos", "viejo"),
    ("Título A–Z", "az"),
    ("Título Z–A", "za"),
];
const TYPE_OPTIONS: [(&str, Option<&str>); 4] = [
    ("Todos", None),
    ("Manhua", Some("manhua")),
    ("Manhwa", Some("manhwa")),
    ("Manga", Some("manga")),
];
const STATUS_OPTIONS: [(&str, Option<&str>); 5] = [
    ("Todos", None),
    ("En emisión", Some("emision")),
    ("Finalizado", Some("finalizado")),
    ("Pausado", Some("pausado")),
    ("Hiatus", Some("hiatus")),
];

#[derive(Debug, Default)]
pub(crate) struct Browse {
    pub query: String,
    pub sort: &'static str,
    pub kind: Option<&'static str>,
    pub status: Option<&'static str>,
    pub genres: Vec<String>,
}

impl Browse {
    pub(crate) fn sorted_by(sort: &'static str) -> Self {
        Self {
            sort,
            ..Self::default()
        }
    }

    pub(crate) fn from_changes(
        query: &str,
        changes: &[FilterChange],
        genres: Option<&[String]>,
    ) -> Self {
        let mut browse = Self {
            query: query.trim().to_owned(),
            sort: POPULAR_SORT,
            ..Self::default()
        };
        browse.sort = option_value(changes, SORT_POSITION, &SORT_OPTIONS, POPULAR_INDEX)
            .unwrap_or(POPULAR_SORT);
        browse.kind = option_value(changes, TYPE_POSITION, &TYPE_OPTIONS, 0).flatten();
        browse.status = option_value(changes, STATUS_POSITION, &STATUS_OPTIONS, 0).flatten();
        if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
            browse.genres = checked_genres(changes, genres);
        }
        browse
    }

    pub(crate) fn query_pairs(&self, page: i32) -> Vec<(&'static str, String)> {
        let mut pairs = Vec::new();
        if !self.query.is_empty() {
            pairs.push(("q", self.query.clone()));
        }
        if let Some(kind) = self.kind {
            pairs.push(("tipo", kind.to_owned()));
        }
        if let Some(status) = self.status {
            pairs.push(("estado", status.to_owned()));
        }
        pairs.extend(self.genres.iter().map(|genre| ("generos[]", genre.clone())));
        pairs.push(("orden", self.sort.to_owned()));
        pairs.push(("page", page.to_string()));
        pairs
    }
}

fn option_value<T: Copy>(
    changes: &[FilterChange],
    position: usize,
    options: &[(&str, T)],
    default: usize,
) -> Option<T> {
    let index = changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(position))
        .find_map(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .unwrap_or(default);
    options.get(index).map(|(_, value)| *value)
}

fn checked_genres(changes: &[FilterChange], genres: &[String]) -> Vec<String> {
    let mut checked = vec![false; genres.len()];
    for change in changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(GENRE_POSITION))
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let (Ok(index), Some(state)) = (usize::try_from(inner.position), inner.check_box_state)
        else {
            continue;
        };
        if let Some(slot) = checked.get_mut(index) {
            *slot = state;
        }
    }
    genres
        .iter()
        .zip(checked)
        .filter(|(_, state)| *state)
        .map(|(genre, _)| genre.clone())
        .collect()
}

pub(crate) fn filter_list(genres: Option<&[String]>) -> Vec<Filter> {
    let sort = Filter::Select {
        name: "Ordenar por".to_owned(),
        values: SORT_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(POPULAR_INDEX).unwrap_or(0),
    };
    let kind = select("Tipo", TYPE_OPTIONS.iter().map(|(label, _)| *label));
    let status = select("Estado", STATUS_OPTIONS.iter().map(|(label, _)| *label));
    let Some(genres) = genres else {
        return vec![
            sort,
            kind,
            status,
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ];
    };
    let mut filters = vec![sort, kind, status];
    if !genres.is_empty() {
        filters.push(Filter::Group {
            name: "Géneros".to_owned(),
            filters: genres
                .iter()
                .map(|genre| Filter::CheckBox {
                    name: genre.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    filters
}

fn select<'a>(name: &str, values: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.map(str::to_owned).collect(),
        default: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_genres_the_hint_follows_the_basic_filters() {
        let filters = filter_list(None);
        assert_eq!(filters.len(), 5);
        assert!(matches!(*filters.get(4).unwrap(), Filter::Header { .. }));
    }

    #[test]
    fn query_pairs_follow_the_site_parameter_order() {
        let browse = Browse {
            query: "love".to_owned(),
            sort: POPULAR_SORT,
            kind: Some("manga"),
            status: None,
            genres: vec!["Acción".to_owned()],
        };
        let pairs: Vec<&str> = browse.query_pairs(2).iter().map(|(key, _)| *key).collect();
        assert_eq!(pairs, ["q", "tipo", "generos[]", "orden", "page"]);
    }

    #[test]
    fn sort_defaults_to_popular_when_no_sort_change_is_sent() {
        let browse = Browse::from_changes("", &[], None);
        assert_eq!(browse.sort, POPULAR_SORT);
        assert_eq!(browse.kind, None);
    }
}
