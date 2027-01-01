use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRES: [(&str, &str); 19] = [
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Boys Love", "boys_love"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Girls Love", "girls_love"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("LGBTQ+", "lgbtq_plus"),
    ("Mystery", "mystery"),
    ("One Shot", "one_shot"),
    ("Romance", "romance"),
    ("Sci-Fi", "sci_fi"),
    ("Slice Of Life", "slice_of_life"),
    ("Sport", "sport"),
    ("Super Hero", "super_hero"),
    ("Supernatural", "supernatural"),
];

pub(crate) const GENRE_FILTER_POSITION: i32 = 0;

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![Filter::Group {
        name: "Genres".to_owned(),
        filters: GENRES
            .iter()
            .map(|(name, _)| Filter::CheckBox {
                name: (*name).to_owned(),
                default: false,
            })
            .collect(),
    }]
}

pub(crate) fn selected_genres(changes: &[FilterChange]) -> Vec<String> {
    let mut selected = vec![false; GENRES.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == GENRE_FILTER_POSITION)
    {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = value;
        }
    }
    GENRES
        .iter()
        .zip(selected)
        .filter(|(_, checked)| *checked)
        .map(|((_, id), _)| (*id).to_owned())
        .collect()
}

pub(crate) fn genre_name(id: &str) -> String {
    GENRES
        .iter()
        .find(|(_, value)| *value == id)
        .map_or_else(|| id.to_owned(), |(name, _)| (*name).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checked_genre_becomes_its_id() {
        let change = FilterChange {
            position: GENRE_FILTER_POSITION,
            group_change: Some(Box::new(FilterChange {
                position: 3,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(selected_genres(&[change]), vec!["comedy".to_owned()]);
    }

    #[test]
    fn an_unknown_genre_id_keeps_itself_as_the_name() {
        assert_eq!(genre_name("boys_love"), "Boys Love");
        assert_eq!(genre_name("unknown"), "unknown");
    }
}
