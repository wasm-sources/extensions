use ext_common::api::{Filter, FilterChange};

pub(crate) const TYPES: [(&str, &str); 4] = [
    ("Todos", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];

pub(crate) const CHAPTERS: [(&str, &str); 5] = [
    ("Todos", ""),
    ("10+ caps", "10"),
    ("30+ caps", "30"),
    ("50+ caps", "50"),
    ("100+ caps", "100"),
];

pub(crate) const TYPE_POSITION: i32 = 0;
pub(crate) const CHAPTERS_POSITION: i32 = 1;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Tipo".to_owned(),
            values: TYPES.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Capítulos".to_owned(),
            values: CHAPTERS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Pulse 'Restablecer' para cargar los filtros".to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn selected_type(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == TYPE_POSITION)?
        .select_state?;
    let index = usize::try_from(state).ok()?;
    TYPES.get(index).map(|(_, value)| *value)
}

#[must_use]
pub(crate) fn selected_chapters(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == CHAPTERS_POSITION)?
        .select_state?;
    let index = usize::try_from(state).ok()?;
    CHAPTERS.get(index).map(|(_, value)| *value)
}

#[must_use]
pub(crate) fn selected_genres(_changes: &[FilterChange]) -> Vec<&'static str> {
    Vec::new()
}
