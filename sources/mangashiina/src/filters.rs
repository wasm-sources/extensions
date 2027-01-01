use ext_common::api::{Filter, FilterChange, TriState};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::dto::{FilterData, MangaDto};

pub(crate) const SORTS: &[&str] = &["Más vistos", "Actualizados", "Nuevos", "A-Z"];
pub(crate) const SORT_FILTER: usize = 0;
pub(crate) const TYPE_FILTER: usize = 1;
pub(crate) const GENRE_FILTER: usize = 2;
pub(crate) const VIEWS: usize = 0;
pub(crate) const UPDATED: usize = 1;
pub(crate) const NEWEST: usize = 2;

pub(crate) fn normalized(text: &str) -> String {
    text.nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .collect::<String>()
        .to_lowercase()
}

pub(crate) fn sort_filter(state: usize) -> Filter {
    Filter::Select {
        name: "Ordenar por".to_owned(),
        values: SORTS.iter().map(|value| (*value).to_owned()).collect(),
        default: i32::try_from(state).unwrap_or(0),
    }
}

pub(crate) fn type_filter(types: &[String]) -> Filter {
    let mut values = vec!["Todos".to_owned()];
    values.extend(types.iter().cloned());
    Filter::Select {
        name: "Tipo".to_owned(),
        values,
        default: 0,
    }
}

pub(crate) fn genre_filter(genres: &[String]) -> Filter {
    Filter::Group {
        name: "Géneros".to_owned(),
        filters: genres
            .iter()
            .map(|name| Filter::TriState {
                name: name.clone(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn selected_type(changes: &[FilterChange], types: &[String]) -> Option<String> {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position) == Ok(TYPE_FILTER))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())?;
    let index = state.checked_sub(1)?;
    types.get(index).cloned()
}

pub(crate) fn genre_matches(
    changes: &[FilterChange],
    genres: &[String],
    manga_genres: &[String],
) -> bool {
    let mut result = true;
    for change in changes {
        let Some(group) = change.group_change.as_deref() else {
            continue;
        };
        if usize::try_from(change.position) != Ok(GENRE_FILTER) {
            continue;
        }
        let Some(state) = group.tri_state else {
            continue;
        };
        let Ok(position) = usize::try_from(group.position) else {
            continue;
        };
        let Some(name) = genres.get(position) else {
            continue;
        };
        let included = manga_genres.contains(name);
        match state {
            TriState::Include => result = result && included,
            TriState::Exclude => result = result && !included,
            TriState::Ignore => {}
        }
    }
    result
}

pub(crate) fn sort_state(changes: &[FilterChange]) -> usize {
    changes
        .iter()
        .find(|change| usize::try_from(change.position) == Ok(SORT_FILTER))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(VIEWS)
}

pub(crate) fn sort_mangas(mut mangas: Vec<MangaDto>, state: usize) -> Vec<MangaDto> {
    match state {
        VIEWS => mangas.sort_by_cached_key(|manga| std::cmp::Reverse(manga.total_views)),
        UPDATED => mangas.sort_by(|left, right| right.latest_update_at.cmp(&left.latest_update_at)),
        NEWEST => mangas.sort_by(|left, right| right.published_at.cmp(&left.published_at)),
        _ => mangas.sort_by_cached_key(|manga| normalized(&manga.titulo)),
    }
    mangas
}

pub(crate) fn filter_data(mangas: &[MangaDto]) -> FilterData {
    let mut types: Vec<String> = Vec::new();
    let mut genres: Vec<String> = Vec::new();
    for manga in mangas {
        if let Some(kind) = manga.tipo.clone()
            && !types.contains(&kind)
        {
            types.push(kind);
        }
        for genre in &manga.genres {
            if !genres.contains(genre) {
                genres.push(genre.clone());
            }
        }
    }
    types.sort_by_cached_key(|kind| normalized(kind));
    genres.sort_by_cached_key(|genre| normalized(genre));
    FilterData { types, genres }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<MangaDto> {
        serde_json::from_str(
            r#"[{"id": 1, "titulo": "Ábaco", "totalViews": 5, "published_at": "2024-01-01 00:00:00", "latest_update_at": "2024-01-02 00:00:00"},
                {"id": 2, "titulo": "Zorro", "totalViews": 9, "published_at": "2024-02-01 00:00:00", "latest_update_at": "2024-02-02 00:00:00"}]"#,
        )
        .unwrap()
    }

    #[test]
    fn normalizes_accents_and_case() {
        assert_eq!(normalized("Reencarnación"), "reencarnacion");
        assert_eq!(normalized("  ÑANDÚ "), "  nandu ");
    }

    #[test]
    fn sorts_by_each_option() {
        let views = sort_mangas(catalog(), VIEWS);
        assert_eq!(
            views.first().map(|manga| manga.titulo.clone()),
            Some("Zorro".to_owned())
        );
        let updated = sort_mangas(catalog(), UPDATED);
        assert_eq!(
            updated.first().map(|manga| manga.titulo.clone()),
            Some("Zorro".to_owned())
        );
        let newest = sort_mangas(catalog(), NEWEST);
        assert_eq!(
            newest.first().map(|manga| manga.titulo.clone()),
            Some("Zorro".to_owned())
        );
        let alphabetical = sort_mangas(catalog(), 3);
        assert_eq!(
            alphabetical.first().map(|manga| manga.titulo.clone()),
            Some("Ábaco".to_owned())
        );
    }

    #[test]
    fn matches_tri_state_genres() {
        let changes = [FilterChange {
            position: 2,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                text_state: Some("Mujer".to_owned()),
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        let genres = vec!["Mujer".to_owned()];
        assert!(genre_matches(&changes, &genres, &["Mujer".to_owned()]));
        assert!(!genre_matches(&changes, &genres, &["Romance".to_owned()]));
        assert!(genre_matches(&[], &genres, &[]));
    }
}
