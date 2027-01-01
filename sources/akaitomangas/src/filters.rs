use ext_common::api::{Filter, FilterChange};

pub(crate) const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

pub(crate) const SECTIONS: &[(&str, &str); 2] = &[("Projetos", "projetos"), ("Hentai", "hentai")];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Em Andamento", "ACTIVE"),
    ("Em Dia", "UP_TO_DATE"),
    ("Completo", "FINISHED"),
    ("Hiato", "HIATUS"),
    ("Dropado", "DROPPED"),
    ("Em Breve", "COMING_SOON"),
];

#[must_use]
pub(crate) fn build(genres: Option<&[String]>) -> Vec<Filter> {
    let mut out = vec![
        Filter::Header {
            name: "Filtros são ignorados na busca por texto".to_owned(),
        },
        Filter::Select {
            name: "Seção".to_owned(),
            values: SECTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Status".to_owned(),
            filters: STATUSES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ];
    if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
        out.push(Filter::Group {
            name: "Gêneros".to_owned(),
            filters: genres
                .iter()
                .map(|name| Filter::CheckBox {
                    name: name.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    out.push(Filter::Text {
        name: "Autor".to_owned(),
        default: String::new(),
    });
    out.push(Filter::Text {
        name: "Artista".to_owned(),
        default: String::new(),
    });
    out
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub section: usize,
    pub status: Option<String>,
    pub genre: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
}

#[must_use]
pub(crate) fn state(changes: &[FilterChange], genres: Option<&[String]>) -> SearchState {
    let genres = genres.filter(|genres| !genres.is_empty());
    let author_position = if genres.is_some() { 4 } else { 3 };
    let genre_options: Vec<&str> = genres.map_or_else(Vec::new, |genres| {
        genres.iter().map(String::as_str).collect()
    });
    SearchState {
        section: section_index(changes),
        status: group_values(
            changes,
            2,
            &STATUSES.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
        ),
        genre: genres.and_then(|_| group_values(changes, 3, &genre_options)),
        author: text_value(changes, author_position),
        artist: text_value(changes, author_position + 1),
    }
}

fn section_index(changes: &[FilterChange]) -> usize {
    changes
        .iter()
        .filter(|change| position(change) == Some(1))
        .find_map(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < SECTIONS.len())
        .unwrap_or(0)
}

fn group_values(changes: &[FilterChange], at: usize, options: &[&str]) -> Option<String> {
    let mut state = vec![false; options.len()];
    for change in changes.iter().filter(|change| position(change) == Some(at)) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(checked) = inner.check_box_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    let selected: Vec<&str> = options
        .iter()
        .copied()
        .zip(state)
        .filter_map(|(value, checked)| checked.then_some(value))
        .collect();
    (!selected.is_empty()).then(|| selected.join(","))
}

fn text_value(changes: &[FilterChange], at: usize) -> Option<String> {
    changes
        .iter()
        .filter(|change| position(change) == Some(at))
        .find_map(|change| {
            let text = change.text_state.as_deref()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
}

fn position(change: &FilterChange) -> Option<usize> {
    usize::try_from(change.position).ok()
}

#[must_use]
pub(crate) fn section_path(section: usize) -> &'static str {
    SECTIONS
        .get(section)
        .map_or(SECTIONS[0].1, |(_, path)| *path)
}
