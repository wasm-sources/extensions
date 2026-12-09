use ext_common::api::{Filter, FilterChange, SortSelection};

pub const SORT_NAMES: [&str; 6] = ["Views", "Name", "Updated", "Added", "Chapters", "Followers"];

pub const TYPES: [(&str, &str); 12] = [
    ("All", ""),
    ("Webtoon", "1"),
    ("Manhwa", "2"),
    ("Manhua", "3"),
    ("Manga", "4"),
    ("Manhwa +19", "5"),
    ("+19 Uncensored", "6"),
    ("BL Uncensored", "7"),
    ("Manhwa BL", "8"),
    ("Novel", "9"),
    ("Manhua BL", "10"),
    ("Visual novel", "11"),
];

pub const STATUSES: [(&str, &str); 6] = [
    ("All", ""),
    ("Ongoing", "1"),
    ("Paused", "2"),
    ("Abandoned", "3"),
    ("Completed", "4"),
    ("Cancelled", "5"),
];

pub const GENRES: [(&str, &str); 64] = [
    ("All", ""),
    ("Action", "1"),
    ("Adventure", "2"),
    ("Animation", "3"),
    ("Apocalyptic", "4"),
    ("Boys Love", "5"),
    ("Comedy", "6"),
    ("Crime", "7"),
    ("Cyberpunk", "8"),
    ("Demons", "9"),
    ("Drama", "10"),
    ("Ecchi", "11"),
    ("Family", "12"),
    ("Fantasy", "13"),
    ("Foreign", "14"),
    ("Gender Bender", "15"),
    ("Girls Love", "16"),
    ("Gore", "17"),
    ("Harem", "18"),
    ("History", "19"),
    ("Horror", "20"),
    ("Kids", "21"),
    ("Magic", "22"),
    ("Martial Arts", "23"),
    ("Mecha", "24"),
    ("Military", "25"),
    ("Mystery", "26"),
    ("Music", "27"),
    ("Parody", "28"),
    ("Police", "29"),
    ("Psychological", "30"),
    ("Reality", "31"),
    ("Reincarnation", "32"),
    ("Romance", "33"),
    ("Samurai", "34"),
    ("School Life", "35"),
    ("Sci-Fi", "36"),
    ("Slice of Life", "37"),
    ("Soap Opera", "38"),
    ("Sports", "39"),
    ("Supernatural", "40"),
    ("Super Power", "41"),
    ("Survival", "42"),
    ("Thriller", "43"),
    ("Tragedy", "44"),
    ("Vampires", "45"),
    ("Virtual Reality", "46"),
    ("War", "47"),
    ("Western", "48"),
    ("Dungeon", "49"),
    ("Systems", "50"),
    ("Revenge", "51"),
    ("Regression", "52"),
    ("Isekai", "53"),
    ("Video Games", "54"),
    ("Villainess", "55"),
    ("Adult", "56"),
    ("Smut", "57"),
    ("Transmigration", "58"),
    ("Ghosts", "59"),
    ("Dragons", "60"),
    ("Beasts", "61"),
    ("Aliens", "62"),
    ("Omegaverse", "63"),
];

pub const SORT_POSITION: i32 = 0;
pub const TYPE_POSITION: i32 = 2;
pub const STATUS_POSITION: i32 = 3;
pub const GENRE_POSITION: i32 = 4;

#[must_use]
pub fn filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORT_NAMES.iter().map(|name| (*name).to_owned()).collect(),
            default: Some(SortSelection {
                index: 2,
                ascending: false,
            }),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: TYPES.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Genre".to_owned(),
            values: GENRES.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
    ]
}

pub fn sort_selection(changes: &[FilterChange]) -> Option<SortSelection> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state)
}

#[must_use]
pub fn sort_order(selection: Option<SortSelection>) -> String {
    const ORDERS: [&str; 6] = ["1", "2", "3", "4", "5", "6"];
    let index = selection
        .map(|selection| selection.index)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| ORDERS.get(index))
        .copied();
    index.unwrap_or("3").to_owned()
}

#[must_use]
pub fn sort_direction(selection: Option<SortSelection>) -> &'static str {
    if selection.is_some_and(|selection| selection.ascending) {
        "asc"
    } else {
        "desc"
    }
}

#[must_use]
pub fn selected(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < options.len())
        .unwrap_or(0);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_list_matches_the_kotlin_order() {
        let filters = filters();
        assert!(matches!(
            filters.first(),
            Some(Filter::Sort { name, default: Some(selection), .. })
                if name == "Sort by" && selection.index == 2 && !selection.ascending
        ));
        assert!(matches!(filters.get(1), Some(Filter::Separator { .. })));
        assert!(matches!(
            filters.get(4),
            Some(Filter::Select { name, values, .. }) if name == "Genre" && values.len() == GENRES.len()
        ));
    }

    #[test]
    fn sort_selections_map_to_the_api_orderby_values() {
        assert_eq!(sort_order(None), "3");
        for (index, expected) in ["1", "2", "3", "4", "5", "6"].iter().enumerate() {
            let selection = SortSelection {
                index: i32::try_from(index).unwrap(),
                ascending: false,
            };
            assert_eq!(&sort_order(Some(selection)), expected);
        }
        let unknown = SortSelection {
            index: 9,
            ascending: false,
        };
        assert_eq!(sort_order(Some(unknown)), "3");
    }

    #[test]
    fn sort_direction_follows_the_ascending_flag() {
        assert_eq!(sort_direction(None), "desc");
        assert_eq!(
            sort_direction(Some(SortSelection {
                index: 2,
                ascending: true
            })),
            "asc"
        );
    }

    #[test]
    fn selections_map_to_their_query_values() {
        let change = |state| FilterChange {
            position: TYPE_POSITION,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(selected(&[change(2)], TYPE_POSITION, &TYPES), "2");
        assert_eq!(selected(&[change(11)], TYPE_POSITION, &TYPES), "11");
        assert_eq!(selected(&[change(99)], TYPE_POSITION, &TYPES), "");
        assert_eq!(
            selected(
                &[FilterChange {
                    position: GENRE_POSITION,
                    select_state: Some(32),
                    ..FilterChange::default()
                }],
                GENRE_POSITION,
                &GENRES
            ),
            "32"
        );
        assert_eq!(
            selected(
                &[FilterChange {
                    position: STATUS_POSITION,
                    select_state: Some(4),
                    ..FilterChange::default()
                }],
                STATUS_POSITION,
                &STATUSES
            ),
            "4"
        );
    }
}
