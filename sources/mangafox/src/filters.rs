use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const NAME_POSITION: i32 = 0;
pub(crate) const TYPE_POSITION: i32 = 1;
pub(crate) const COMPLETED_POSITION: i32 = 2;
pub(crate) const AUTHOR_POSITION: i32 = 3;
pub(crate) const ARTIST_POSITION: i32 = 4;
pub(crate) const RATING_POSITION: i32 = 5;
pub(crate) const YEAR_POSITION: i32 = 6;
pub(crate) const GENRE_POSITION: i32 = 7;

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Any", "0"),
    ("Japanese Manga", "1"),
    ("Korean Manhwa", "2"),
    ("Chinese Manhua", "3"),
    ("European Manga", "4"),
    ("American Manga", "5"),
    ("HongKong Manga", "6"),
    ("Other Manga", "7"),
];
const COMPLETED_OPTIONS: &[(&str, &str)] = &[("Either", "0"), ("Yes", "2"), ("No", "1")];
const METHODS: &[(&str, &str)] = &[("contain", "cw"), ("begin", "bw"), ("end", "ew")];
const RATING_METHODS: &[(&str, &str)] = &[("is", "eq"), ("less than", "lt"), ("more than", "gt")];
const RATING_VALUES: &[(&str, &str)] = &[
    ("any star", ""),
    ("no star", "0"),
    ("1 star", "1"),
    ("2 stars", "2"),
    ("3 stars", "3"),
    ("4 stars", "4"),
    ("5 stars", "5"),
];
const YEAR_METHODS: &[(&str, &str)] = &[("on", "eq"), ("before", "lt"), ("after", "gt")];
const GENRES: &[(&str, i32)] = &[
    ("Action", 1),
    ("Adventure", 2),
    ("Comedy", 3),
    ("Drama", 4),
    ("Fantasy", 5),
    ("Martial Arts", 6),
    ("Shounen", 7),
    ("Horror", 8),
    ("Supernatural", 9),
    ("Harem", 10),
    ("Psychological", 11),
    ("Romance", 12),
    ("School Life", 13),
    ("Shoujo", 14),
    ("Mystery", 15),
    ("Sci-fi", 16),
    ("Seinen", 17),
    ("Tragedy", 18),
    ("Ecchi", 19),
    ("Sports", 20),
    ("Slice of Life", 21),
    ("Mature", 22),
    ("Shoujo Ai", 23),
    ("Webtoons", 24),
    ("Doujinshi", 25),
    ("One Shot", 26),
    ("Smut", 27),
    ("Yaoi", 28),
    ("Josei", 29),
    ("Historical", 30),
    ("Shounen Ai", 31),
    ("Gender Bender", 32),
    ("Adult", 33),
    ("Yuri", 34),
    ("Mecha", 35),
    ("Lolicon", 36),
    ("Shotacon", 37),
];

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn text(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

fn method_and_text(group: &str, field: &str, methods: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: group.to_owned(),
        filters: vec![select("Method", methods), text(field)],
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        text("Name"),
        select("Type", TYPE_OPTIONS),
        select("Completed Series", COMPLETED_OPTIONS),
        method_and_text("Author", "Author", METHODS),
        method_and_text("Artist", "Artist", METHODS),
        Filter::Group {
            name: "Rating".to_owned(),
            filters: vec![
                select("Method", RATING_METHODS),
                select("Rating", RATING_VALUES),
            ],
        },
        method_and_text("Release year", "Release year", YEAR_METHODS),
        Filter::Group {
            name: "Genre".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::TriState {
                    name: (*name).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ]
}

pub(crate) struct SearchQuery {
    pub params: Vec<(&'static str, String)>,
    pub genres: Vec<i32>,
    pub excluded_genres: Vec<i32>,
}

fn state_of(change: Option<&FilterChange>) -> usize {
    change
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn option_value<'a>(options: &[(&'a str, &'a str)], state: usize) -> &'a str {
    options.get(state).map_or("", |(_, value)| *value)
}

fn group_child(
    changes: &[FilterChange],
    position: i32,
    child_position: i32,
) -> Option<&FilterChange> {
    changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .find(|child| child.position == child_position)
}

#[must_use]
pub(crate) fn search_query(query: &str, changes: &[FilterChange]) -> SearchQuery {
    let by_position = |position: i32| changes.iter().find(|change| change.position == position);
    let mut params: Vec<(&'static str, String)> = vec![
        ("title", query.to_owned()),
        (
            "name",
            by_position(NAME_POSITION)
                .and_then(|change| change.text_state.clone())
                .unwrap_or_default(),
        ),
        (
            "type",
            option_value(TYPE_OPTIONS, state_of(by_position(TYPE_POSITION))).to_owned(),
        ),
        (
            "st",
            option_value(COMPLETED_OPTIONS, state_of(by_position(COMPLETED_POSITION))).to_owned(),
        ),
    ];
    for (position, method_query, text_query) in [
        (AUTHOR_POSITION, "author_method", "author"),
        (ARTIST_POSITION, "artist_method", "artist"),
    ] {
        params.push((
            method_query,
            option_value(METHODS, state_of(group_child(changes, position, 0))).to_owned(),
        ));
        params.push((
            text_query,
            group_child(changes, position, 1)
                .and_then(|child| child.text_state.clone())
                .unwrap_or_default(),
        ));
    }
    for (child, query_name) in [(0, "rating_method"), (1, "rating")] {
        let options = if child == 0 {
            RATING_METHODS
        } else {
            RATING_VALUES
        };
        params.push((
            query_name,
            option_value(
                options,
                state_of(group_child(changes, RATING_POSITION, child)),
            )
            .to_owned(),
        ));
    }
    params.push((
        "released_method",
        option_value(
            YEAR_METHODS,
            state_of(group_child(changes, YEAR_POSITION, 0)),
        )
        .to_owned(),
    ));
    params.push((
        "released",
        group_child(changes, YEAR_POSITION, 1)
            .and_then(|child| child.text_state.clone())
            .unwrap_or_default(),
    ));
    let mut genres = Vec::new();
    let mut excluded_genres = Vec::new();
    for change in changes
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Ok(index) = usize::try_from(inner.position) else {
            continue;
        };
        let Some((_, id)) = GENRES.get(index) else {
            continue;
        };
        match inner.tri_state {
            Some(TriState::Include) => genres.push(*id),
            Some(TriState::Exclude) => excluded_genres.push(*id),
            Some(TriState::Ignore) | None => {}
        }
    }
    SearchQuery {
        params,
        genres,
        excluded_genres,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_list_keeps_the_original_shape() {
        let filters = filter_list();
        assert_eq!(filters.len(), 8);
        match filters.get(7).unwrap() {
            Filter::Group { name, filters } => {
                assert_eq!(name, "Genre");
                assert_eq!(filters.len(), 37);
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. } => panic!("expected a group"),
        }
    }

    #[test]
    fn an_empty_search_keeps_every_default_parameter() {
        let search = search_query("love", &[]);
        let names: Vec<&str> = search.params.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec![
                "title",
                "name",
                "type",
                "st",
                "author_method",
                "author",
                "artist_method",
                "artist",
                "rating_method",
                "rating",
                "released_method",
                "released"
            ]
        );
        assert_eq!(search.params.first().unwrap().1, "love");
        assert_eq!(search.params.get(2).unwrap().1, "0");
        assert_eq!(search.params.get(4).unwrap().1, "cw");
        assert_eq!(search.genres, Vec::<i32>::new());
    }

    #[test]
    fn genres_split_into_included_and_excluded_ids() {
        let change = |position: i32, state: TriState| FilterChange {
            position: GENRE_POSITION,
            group_change: Some(Box::new(FilterChange {
                position,
                tri_state: Some(state),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let search = search_query(
            "",
            &[change(0, TriState::Include), change(6, TriState::Exclude)],
        );
        assert_eq!(search.genres, vec![1]);
        assert_eq!(search.excluded_genres, vec![7]);
    }

    #[test]
    fn group_filters_read_their_child_changes() {
        let change = |position: i32, child: i32, select: i32, text: &str| FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                select_state: Some(select),
                text_state: (!text.is_empty()).then(|| text.to_owned()),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let search = search_query(
            "",
            &[
                change(AUTHOR_POSITION, 0, 2, ""),
                change(AUTHOR_POSITION, 1, 0, "oda"),
            ],
        );
        let author_method = search
            .params
            .iter()
            .find(|(name, _)| *name == "author_method");
        let author = search.params.iter().find(|(name, _)| *name == "author");
        assert_eq!(author_method.map(|(_, value)| value.as_str()), Some("ew"));
        assert_eq!(author.map(|(_, value)| value.as_str()), Some("oda"));
    }
}
