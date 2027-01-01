use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const SORT_LABELS: &[(&str, &str)] = &[
    ("Relevance", ""),
    ("Latest", "latest"),
    ("A-Z", "alphabet"),
    ("Calificación", "rating"),
    ("Tendencia", "trending"),
    ("Más visto", "views"),
    ("Nuevo", "new-manga"),
];
pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Completado", "end"),
    ("En emisión", "on-going"),
    ("Cancelado", "canceled"),
    ("Pausado", "on-hold"),
];
pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Ahegao", "ahegao"),
    ("Anal", "anal"),
    ("Bestiality", "bestialidad"),
    ("Bondage", "bondage"),
    ("Bukkake", "bukkake"),
    ("Chicas monstruo", "chicas-monstruo"),
    ("Chikan", "chikan"),
    ("Colegialas", "colegialas"),
    ("Comics porno", "comics-porno"),
    ("Dark Skin", "dark-skin"),
    ("Demonios", "demonios"),
    ("Ecchi", "ecchi"),
    ("Embarazadas", "embarazadas"),
    ("Enfermeras", "enfermeras"),
    ("Eroges", "eroges"),
    ("Fantasía", "fantasia"),
    ("Futanari", "futanari"),
    ("Gangbang", "gangbang"),
    ("Gemelas", "gemelas"),
    ("Gender Bender", "gender-bender"),
    ("Gore", "gore"),
    ("Handjob", "handjob"),
    ("Harem", "harem"),
    ("Hipnosis", "hipnosis"),
    ("Incesto", "incesto"),
    ("Loli", "loli"),
    ("Maids", "maids"),
    ("Masturbación", "masturbacion"),
    ("Milf", "milf"),
    ("Mind Break", "mind-break"),
    ("My Hero Academia", "my-hero-academia"),
    ("Naruto", "naruto"),
    ("Netorare", "netorare"),
    ("Paizuri", "paizuri"),
    ("Pokemon", "pokemon"),
    ("Profesora", "profesora"),
    ("Prostitución", "prostitucion"),
    ("Romance", "romance"),
    ("Straight Shota", "straight-shota"),
    ("Tentáculos", "tentaculos"),
    ("Virgen", "virgen"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Text {
            name: "Autor".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Año de publicación".to_owned(),
            default: String::new(),
        },
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        group("Estado", STATUSES),
        group("Genres", GENRES),
    ]
}

fn group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) struct SearchState {
    pub author: String,
    pub release: String,
    pub sort: usize,
    pub statuses: Vec<bool>,
    pub genres: Vec<bool>,
}

impl SearchState {
    fn included(options: &[(&'static str, &'static str)], states: &[bool]) -> Vec<&'static str> {
        states
            .iter()
            .zip(options)
            .filter(|(checked, _)| **checked)
            .map(|(_, (_, id))| *id)
            .collect()
    }

    #[must_use]
    pub(crate) fn included_statuses(&self) -> Vec<&'static str> {
        Self::included(STATUSES, &self.statuses)
    }

    #[must_use]
    pub(crate) fn included_genres(&self) -> Vec<&'static str> {
        Self::included(GENRES, &self.genres)
    }
}

#[must_use]
pub(crate) fn search_state(changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState {
        author: String::new(),
        release: String::new(),
        sort: 0,
        statuses: vec![false; STATUSES.len()],
        genres: vec![false; GENRES.len()],
    };
    for change in changes {
        match change.position {
            0 => {
                if let Some(text) = &change.text_state {
                    state.author.clone_from(text);
                }
            }
            1 => {
                if let Some(text) = &change.text_state {
                    state.release.clone_from(text);
                }
            }
            2 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    && index < SORT_LABELS.len()
                {
                    state.sort = index;
                }
            }
            3 => apply_group(&mut state.statuses, change),
            4 => apply_group(&mut state.genres, change),
            _ => {}
        }
    }
    state
}

fn apply_group(slots: &mut [bool], change: &FilterChange) {
    if let Some(inner) = change.group_change.as_deref()
        && let Some(slot) = usize::try_from(inner.position)
            .ok()
            .and_then(|index| slots.get_mut(index))
    {
        *slot = inner.tri_state == Some(TriState::Include);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_change(position: i32, index: i32) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: index,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn sort_values_are_indexed() {
        assert_eq!(SORT_LABELS.first().unwrap().1, "");
        assert_eq!(SORT_LABELS.get(2).unwrap().1, "alphabet");
        assert_eq!(SORT_LABELS.get(6).unwrap().1, "new-manga");
    }

    #[test]
    fn state_reads_text_selects_and_groups() {
        let state = search_state(&[
            FilterChange {
                position: 0,
                text_state: Some("Kemuri".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(3),
                ..FilterChange::default()
            },
            group_change(3, 1),
            group_change(4, 0),
            group_change(4, 2),
        ]);
        assert_eq!(state.author, "Kemuri");
        assert_eq!(state.sort, 3);
        assert_eq!(state.included_statuses(), vec!["on-going"]);
        assert_eq!(state.included_genres(), vec!["ahegao", "bestialidad"]);
    }

    #[test]
    fn defaults_include_nothing() {
        let state = search_state(&[]);
        assert_eq!(state.sort, 0);
        assert_eq!(state.included_statuses(), Vec::<&str>::new());
        assert_eq!(state.included_genres(), Vec::<&str>::new());
    }
}
