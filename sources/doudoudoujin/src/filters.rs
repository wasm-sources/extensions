use ext_common::api::{Filter, FilterChange};

const GENRES: &[(&str, &str)] = &[
    ("BL", "bl"),
    ("R18", "r18"),
    ("Shojo", "shojo"),
    ("Shonen", "shonen"),
    ("TL", "tl"),
];

const GENRE_POSITION: i32 = 0;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    let mut values = vec!["All".to_owned()];
    values.extend(GENRES.iter().map(|(label, _)| (*label).to_owned()));
    vec![Filter::Select {
        name: "Genre".to_owned(),
        values,
        default: 0,
    }]
}

#[must_use]
pub(crate) fn genre_slug(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .find(|change| change.position == GENRE_POSITION)
        .and_then(|change| change.select_state)?;
    let index = usize::try_from(state.checked_sub(1)?).ok()?;
    GENRES.get(index).map(|(_, slug)| *slug)
}
