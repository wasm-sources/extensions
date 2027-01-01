use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const METHODS: &[(&str, &str)] = &[
    ("Contains", "cw"),
    ("Begins with", "bw"),
    ("Ends with", "ew"),
];

pub(crate) const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Show All", ""),
    ("Shounen", "SHOUNEN"),
    ("Seinen", "SEINEN"),
    ("Shoujo", "SHOUJO"),
    ("Yaoi", "YAOI"),
    ("Shoujo Ai", "SHOJO AI"),
    ("Josei", "JOSEI"),
    ("Shounen Ai", "SHOUNEN AI"),
    ("Yuri", "YURI"),
];

pub(crate) const GENRES: &[&str; 34] = &[
    "4 Koma",
    "Action",
    "Adventure",
    "Comedy",
    "Cooking",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Historical",
    "Horror",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Music",
    "Mystery",
    "One Shot",
    "Psychological",
    "Reverse Harem",
    "Romance",
    "School Life",
    "Sci Fi",
    "Shotacon",
    "Slice Of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Suspense",
    "Tragedy",
    "Vampire",
    "Webtoons",
    "Youkai",
];

pub(crate) const STATUSES: &[(&str, &str)] =
    &[("Show All", ""), ("Completed", "1"), ("Ongoing", "0")];

pub(crate) const RELEASED_METHODS: &[(&str, &str)] =
    &[("On", "eq"), ("Before", "lt"), ("After", "gt")];

pub(crate) const RATINGS: &[(&str, &str)] = &[
    ("Any star", ""),
    ("1 star", "1"),
    ("2 stars", "2"),
    ("3 stars", "3"),
    ("4 stars", "4"),
    ("5 stars", "5"),
];

pub(crate) const RATING_METHODS: &[(&str, &str)] =
    &[("Is", "eq"), ("Less than", "lt"), ("More than", "gt")];

pub(crate) const TITLE_METHOD_POSITION: i32 = 0;
pub(crate) const AUTHOR_POSITION: i32 = 1;
pub(crate) const AUTHOR_METHOD_POSITION: i32 = 2;
pub(crate) const ARTIST_POSITION: i32 = 3;
pub(crate) const ARTIST_METHOD_POSITION: i32 = 4;
pub(crate) const DEMOGRAPHIC_POSITION: i32 = 5;
pub(crate) const GENRE_POSITION: i32 = 6;
pub(crate) const STATUS_POSITION: i32 = 7;
pub(crate) const RELEASED_POSITION: i32 = 8;
pub(crate) const RELEASED_METHOD_POSITION: i32 = 9;
pub(crate) const RATING_POSITION: i32 = 10;
pub(crate) const RATING_METHOD_POSITION: i32 = 11;

fn select(name: &str, values: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Title Method", METHODS, 0),
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        select("Author Method", METHODS, 0),
        Filter::Text {
            name: "Artist".to_owned(),
            default: String::new(),
        },
        select("Artist Method", METHODS, 0),
        select("Demographic", DEMOGRAPHICS, 0),
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|genre| Filter::TriState {
                    name: (*genre).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        select("Status", STATUSES, 0),
        Filter::Text {
            name: "Year of Released (e.g. 2020)".to_owned(),
            default: String::new(),
        },
        select("Year of Released Method", RELEASED_METHODS, 0),
        select("Rating", RATINGS, 0),
        select("Rating Method", RATING_METHODS, 0),
    ]
}

fn selected(values: &[(&'static str, &'static str)], state: i32) -> &'static str {
    usize::try_from(state)
        .ok()
        .and_then(|index| values.get(index))
        .map_or("", |(_, value)| *value)
}

fn entered(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn state_of(changes: &[FilterChange], position: i32) -> i32 {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| change.select_state)
        .unwrap_or(0)
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub title_method: String,
    pub author: String,
    pub author_method: String,
    pub artist: String,
    pub artist_method: String,
    pub demographic: String,
    pub genres: Vec<(&'static str, &'static str)>,
    pub status: String,
    pub released: String,
    pub released_method: String,
    pub rating: String,
    pub rating_method: String,
}

impl SearchState {
    #[must_use]
    pub(crate) fn new(changes: &[FilterChange]) -> Self {
        let mut genres = [TriState::Ignore; GENRES.len()];
        for change in changes {
            if change.position == GENRE_POSITION
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(index) = usize::try_from(inner.position)
                && let Some(slot) = genres.get_mut(index)
                && let Some(tristate) = inner.tri_state
            {
                *slot = tristate;
            }
        }
        let genre_params: Vec<(&'static str, &'static str)> = genres
            .iter()
            .enumerate()
            .filter_map(|(index, tristate)| match tristate {
                TriState::Include => Some(((*GENRES.get(index).unwrap_or(&GENRES[0])), "1")),
                TriState::Exclude => Some(((*GENRES.get(index).unwrap_or(&GENRES[0])), "2")),
                TriState::Ignore => None,
            })
            .collect();
        Self {
            title_method: selected(METHODS, state_of(changes, TITLE_METHOD_POSITION)).to_owned(),
            author: entered(changes, AUTHOR_POSITION).trim().to_owned(),
            author_method: selected(METHODS, state_of(changes, AUTHOR_METHOD_POSITION)).to_owned(),
            artist: entered(changes, ARTIST_POSITION).trim().to_owned(),
            artist_method: selected(METHODS, state_of(changes, ARTIST_METHOD_POSITION)).to_owned(),
            demographic: selected(DEMOGRAPHICS, state_of(changes, DEMOGRAPHIC_POSITION)).to_owned(),
            genres: genre_params,
            status: selected(STATUSES, state_of(changes, STATUS_POSITION)).to_owned(),
            released: entered(changes, RELEASED_POSITION).trim().to_owned(),
            released_method: selected(
                RELEASED_METHODS,
                state_of(changes, RELEASED_METHOD_POSITION),
            )
            .to_owned(),
            rating: selected(RATINGS, state_of(changes, RATING_POSITION)).to_owned(),
            rating_method: selected(RATING_METHODS, state_of(changes, RATING_METHOD_POSITION))
                .to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_recorded_filter_layout() {
        let filters = filter_list();
        assert_eq!(filters.len(), 12);
        assert!(matches!(*filters.first().unwrap(), Filter::Select { .. }));
        assert!(matches!(*filters.get(6).unwrap(), Filter::Group { .. }));
        assert!(matches!(*filters.get(11).unwrap(), Filter::Select { .. }));
    }

    #[test]
    fn defaults_match_the_original_states() {
        let state = SearchState::new(&[]);
        assert_eq!(state.title_method, "cw");
        assert_eq!(state.author_method, "cw");
        assert_eq!(state.artist_method, "cw");
        assert_eq!(state.demographic, "");
        assert_eq!(state.status, "");
        assert_eq!(state.released_method, "eq");
        assert_eq!(state.rating, "");
        assert_eq!(state.rating_method, "eq");
        assert_eq!(state.genres.len(), 0);
    }

    #[test]
    fn reads_genre_tristates_in_order() {
        let changes = vec![FilterChange {
            position: GENRE_POSITION,
            group_change: Some(Box::new(FilterChange {
                position: 1,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        let state = SearchState::new(&changes);
        assert_eq!(state.genres, vec![("Action", "1")]);
    }
}
