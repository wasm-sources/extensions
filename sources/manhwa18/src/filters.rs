use ext_common::api::{Filter, FilterChange};

pub(crate) const SORT_LABELS: &[&str] = &[
    "Latest update",
    "New manhwa",
    "Most view",
    "Most like",
    "A - Z",
    "Z - A",
];
pub(crate) const STATUS_LABELS: &[&str] = &["All", "Ongoing", "On hold", "Completed"];
pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Adult", "4"),
    ("Doujinshi", "9"),
    ("Harem", "17"),
    ("Manga", "24"),
    ("Manhwa", "26"),
    ("Mature", "28"),
    ("NTR", "33"),
    ("Romance", "36"),
    ("Webtoon", "57"),
    ("Action", "59"),
    ("Comedy", "60"),
    ("BL", "61"),
    ("Horror", "62"),
    ("Raw", "63"),
    ("Uncensore", "64"),
    ("Art", "65"),
    ("M18Scan", "66"),
    ("Drama", "68"),
    ("Supernatural", "128"),
    ("Seinen", "160"),
    ("Borderline H", "161"),
    ("Full Color", "162"),
    ("Slice of Life", "163"),
    ("Smut", "164"),
    ("Uncensored", "165"),
    ("Webtoons", "166"),
    ("Explicit Sex", "167"),
    ("Cohabitation", "168"),
    ("Delinquents", "169"),
    ("Fetish", "170"),
    ("Nudity", "171"),
    ("Sexual Abuse", "172"),
    ("Sexual Content", "173"),
    ("Fantasy", "174"),
    ("Ghosts", "175"),
    ("Historical", "176"),
    ("School Life", "177"),
    ("Psychological", "178"),
    ("Incest", "179"),
    ("Japanese Webtoons", "180"),
    ("Coworkers", "181"),
    ("Salaryman", "182"),
    ("Siblings", "183"),
    ("Work Life", "184"),
    ("Gyaru", "185"),
    ("Based on Another Work", "186"),
    ("Demons", "187"),
    ("Crime", "188"),
    ("Mystery", "189"),
    ("Reverse Harem", "190"),
    ("Adventure", "191"),
    ("Isekai", "192"),
    ("Magic", "193"),
    ("Thriller", "194"),
    ("Time Travel", "195"),
    ("Reincarnation", "196"),
    ("Sports", "197"),
    ("Medical", "198"),
    ("Sci Fi", "199"),
    ("AI Art", "200"),
    ("Animal Characteristics", "201"),
    ("Monster Girls", "202"),
    ("Violence", "203"),
    ("Collection of Stories", "204"),
    ("Ecchi", "205"),
    ("Monsters", "206"),
    ("Survival", "207"),
];

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Order".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

#[must_use]
pub(crate) const fn sort_value(index: usize) -> &'static str {
    match index {
        1 => "new",
        2 => "top",
        3 => "like",
        4 => "az",
        5 => "za",
        _ => "update",
    }
}

pub(crate) struct SearchState {
    pub sort: usize,
    pub status: usize,
    pub genres: Vec<bool>,
}

impl SearchState {
    #[must_use]
    pub(crate) fn accepted_genres(&self) -> String {
        self.genres
            .iter()
            .zip(GENRES)
            .filter(|(checked, _)| **checked)
            .map(|(_, (_, id))| *id)
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[must_use]
pub(crate) fn search_state(changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState {
        sort: 0,
        status: 0,
        genres: vec![false; GENRES.len()],
    };
    for change in changes {
        match change.position {
            0 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    && index < SORT_LABELS.len()
                {
                    state.sort = index;
                }
            }
            1 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                    && index < STATUS_LABELS.len()
                {
                    state.status = index;
                }
            }
            2 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(checked) = inner.check_box_state
                    && let Some(slot) = usize::try_from(inner.position)
                        .ok()
                        .and_then(|index| state.genres.get_mut(index))
                {
                    *slot = checked;
                }
            }
            _ => {}
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_values_follow_the_selected_index() {
        assert_eq!(sort_value(0), "update");
        assert_eq!(sort_value(2), "top");
        assert_eq!(sort_value(5), "za");
        assert_eq!(sort_value(9), "update");
        assert_eq!(sort_value(1), "new");
    }

    #[test]
    fn state_reads_selects_and_the_genre_group() {
        let state = search_state(&[
            FilterChange {
                position: 0,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(3),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 4,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ]);
        assert_eq!(sort_value(state.sort), "top");
        assert_eq!(state.status, 3);
        assert_eq!(state.accepted_genres(), "4,26");
    }

    #[test]
    fn defaults_have_no_selection() {
        let state = search_state(&[]);
        assert_eq!(state.sort, 0);
        assert_eq!(state.status, 0);
        assert_eq!(state.accepted_genres(), "");
    }
}
