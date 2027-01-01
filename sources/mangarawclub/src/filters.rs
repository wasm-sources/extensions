use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("New", "recently_added"),
    ("Updated", "latest"),
    ("Popular (Daily)", "popular_daily"),
    ("Popular (Weekly)", "popular_weekly"),
    ("Popular (Monthly)", "popular_monthly"),
    ("Popular (All Time)", "popular_all_time"),
    ("Rating", "rating"),
    ("Title (A-Z)", "az"),
    ("Title (Z-A)", "za"),
];

pub(crate) const STATUSES: &[&str] = &["Any", "Ongoing", "Completed", "Hiatus"];

pub(crate) const TYPES: &[&str] = &["Any", "Manga", "Manhwa", "Manhua", "Webtoon"];

pub(crate) const GENRES: &[&str; 34] = &[
    "Action",
    "Adventure",
    "Comedy",
    "Cooking",
    "Manga",
    "Drama",
    "Fantasy",
    "Gender bender",
    "Harem",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Manhua",
    "Manhwa",
    "Martial arts",
    "Mature",
    "Mecha",
    "Medical",
    "Mystery",
    "One shot",
    "Psychological",
    "Romance",
    "School life",
    "Sci fi",
    "Seinen",
    "Shoujo",
    "Shounen",
    "Slice of life",
    "Sports",
    "Supernatural",
    "Tragedy",
    "Webtoons",
    "Ladies",
];

pub(crate) const EXTRAS: &[(&str, &str); 3] = &[
    ("Only completed series", "only_completed"),
    ("At least 50+ chapters translated", "only_translated"),
    ("Hide long hiatus (> 6 months)", "hide_on_break"),
];

pub(crate) const SORT_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;
pub(crate) const TYPE_POSITION: i32 = 2;
pub(crate) const GENRE_POSITION: i32 = 3;
pub(crate) const TAGS_POSITION: i32 = 6;
pub(crate) const MIN_CHAPTERS_POSITION: i32 = 8;
pub(crate) const MAX_CHAPTERS_POSITION: i32 = 9;
pub(crate) const RATING_POSITION: i32 = 12;
pub(crate) const EXTRAS_POSITION: i32 = 14;
pub(crate) const SORT_DEFAULT: i32 = 1;

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    let genre_filters = GENRES
        .iter()
        .map(|genre| Filter::TriState {
            name: (*genre).to_owned(),
            default: TriState::Ignore,
        })
        .collect();
    let extra_filters = EXTRAS
        .iter()
        .map(|(label, _)| Filter::CheckBox {
            name: (*label).to_owned(),
            default: false,
        })
        .collect();
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: SORT_DEFAULT,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES.iter().map(|value| (*value).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Types".to_owned(),
            values: TYPES.iter().map(|value| (*value).to_owned()).collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genre".to_owned(),
            filters: genre_filters,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Separate tags with commas (,)".to_owned(),
        },
        Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Text {
            name: "Minimum Chapter".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Maximum Chapter".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Minimum Rating (e.g.: 1.1, 5.0)".to_owned(),
        },
        Filter::Text {
            name: "Minimum Rating".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Extras".to_owned(),
            filters: extra_filters,
        },
    ]
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub sort: String,
    pub status: String,
    pub work_type: String,
    pub tags: Vec<String>,
    pub min_chapters: Option<String>,
    pub max_chapters: Option<String>,
    pub min_rating: Option<String>,
    pub genres_in: Vec<String>,
    pub genres_ex: Vec<String>,
    pub extras: Vec<&'static str>,
}

impl SearchState {
    #[must_use]
    pub(crate) fn new(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: selected(SORTS, SORT_DEFAULT).to_owned(),
            status: selected_status(STATUSES, 0),
            work_type: selected_status(TYPES, 0),
            ..Self::default()
        };
        let mut genre_states = [TriState::Ignore; GENRES.len()];
        let mut extra_states = [false; EXTRAS.len()];
        for change in changes {
            match change.position {
                SORT_POSITION => {
                    selected(SORTS, change.select_state.unwrap_or(SORT_DEFAULT))
                        .clone_into(&mut state.sort);
                }
                STATUS_POSITION => {
                    state.status = selected_status(STATUSES, change.select_state.unwrap_or(0));
                }
                TYPE_POSITION => {
                    state.work_type = selected_status(TYPES, change.select_state.unwrap_or(0));
                }
                GENRE_POSITION => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Ok(index) = usize::try_from(inner.position)
                        && let Some(slot) = genre_states.get_mut(index)
                        && let Some(tristate) = inner.tri_state
                    {
                        *slot = tristate;
                    }
                }
                TAGS_POSITION => state.tags = split_tags(change.text_state.as_deref()),
                MIN_CHAPTERS_POSITION => {
                    state.min_chapters = present(change.text_state.as_deref());
                }
                MAX_CHAPTERS_POSITION => {
                    state.max_chapters = present(change.text_state.as_deref());
                }
                RATING_POSITION => state.min_rating = min_rating(change.text_state.as_deref()),
                EXTRAS_POSITION => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Ok(index) = usize::try_from(inner.position)
                        && let Some(slot) = extra_states.get_mut(index)
                        && let Some(checked) = inner.check_box_state
                    {
                        *slot = checked;
                    }
                }
                _ => {}
            }
        }
        for (index, tristate) in genre_states.iter().enumerate() {
            match tristate {
                TriState::Include => state
                    .genres_in
                    .push((*GENRES.get(index).unwrap_or(&GENRES[0])).to_owned()),
                TriState::Exclude => state
                    .genres_ex
                    .push((*GENRES.get(index).unwrap_or(&GENRES[0])).to_owned()),
                TriState::Ignore => {}
            }
        }
        for (index, checked) in extra_states.iter().enumerate() {
            if *checked {
                state.extras.push(EXTRAS.get(index).unwrap_or(&EXTRAS[0]).1);
            }
        }
        state
    }
}

#[must_use]
pub(crate) fn changes_are_default(changes: &[FilterChange]) -> bool {
    changes.iter().all(|change| match change.position {
        SORT_POSITION => change.select_state.unwrap_or(SORT_DEFAULT) == SORT_DEFAULT,
        STATUS_POSITION | TYPE_POSITION => change.select_state.unwrap_or(0) == 0,
        GENRE_POSITION => change
            .group_change
            .as_deref()
            .is_none_or(|inner| matches!(inner.tri_state, None | Some(TriState::Ignore))),
        TAGS_POSITION | MIN_CHAPTERS_POSITION | MAX_CHAPTERS_POSITION | RATING_POSITION => {
            change.text_state.as_deref().is_none_or(str::is_empty)
        }
        EXTRAS_POSITION => change
            .group_change
            .as_deref()
            .is_none_or(|inner| inner.check_box_state != Some(true)),
        _ => true,
    })
}

fn selected(values: &[(&'static str, &'static str)], state: i32) -> &'static str {
    usize::try_from(state)
        .ok()
        .and_then(|index| values.get(index))
        .map_or("", |(_, value)| *value)
}

fn selected_status(values: &[&'static str], state: i32) -> String {
    usize::try_from(state)
        .ok()
        .and_then(|index| values.get(index))
        .map_or(String::new(), |value| value.replace("Any", ""))
}

fn present(raw: Option<&str>) -> Option<String> {
    let text = raw.unwrap_or_default();
    (!text.is_empty()).then(|| text.trim().to_owned())
}

fn split_tags(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split(',')
        .filter(|tag| !tag.is_empty())
        .map(|tag| tag.trim().to_owned())
        .collect()
}

fn min_rating(raw: Option<&str>) -> Option<String> {
    let text = raw.unwrap_or_default();
    if text.is_empty() {
        return None;
    }
    let value = text.trim().parse::<f64>().unwrap_or(0.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the original truncates the scaled rating to an integer"
    )]
    let scaled = (value * 10.0) as i64;
    Some(scaled.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    fn text(position: i32, value: &str) -> FilterChange {
        FilterChange {
            position,
            text_state: Some(value.to_owned()),
            ..FilterChange::default()
        }
    }

    fn nested(position: i32, inner: FilterChange) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(inner)),
            ..FilterChange::default()
        }
    }

    #[test]
    fn defaults_match_the_original_selection() {
        let state = SearchState::new(&[]);
        assert_eq!(state.sort, "latest");
        assert_eq!(state.status, "");
        assert_eq!(state.work_type, "");
        assert!(state.genres_in.is_empty() && state.extras.is_empty());
    }

    #[test]
    fn reads_selects_texts_and_groups() {
        let changes = vec![
            select(SORT_POSITION, 7),
            select(STATUS_POSITION, 2),
            text(MIN_CHAPTERS_POSITION, " 20 "),
            text(RATING_POSITION, "4.5"),
            text(TAGS_POSITION, "a, b ,c"),
            nested(
                GENRE_POSITION,
                FilterChange {
                    position: 0,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                },
            ),
            nested(
                GENRE_POSITION,
                FilterChange {
                    position: 15,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                },
            ),
            nested(
                EXTRAS_POSITION,
                FilterChange {
                    position: 2,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                },
            ),
        ];
        let state = SearchState::new(&changes);
        assert_eq!(state.sort, "az");
        assert_eq!(state.status, "Completed");
        assert_eq!(state.min_chapters.as_deref(), Some("20"));
        assert_eq!(state.min_rating.as_deref(), Some("45"));
        assert_eq!(
            state.tags,
            vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]
        );
        assert_eq!(state.genres_in, vec!["Action".to_owned()]);
        assert_eq!(state.genres_ex, vec!["Martial arts".to_owned()]);
        assert_eq!(state.extras, vec!["hide_on_break"]);
    }

    #[test]
    fn default_changes_keep_the_autocomplete_path() {
        assert!(changes_are_default(&[]));
        assert!(changes_are_default(&[select(SORT_POSITION, 1)]));
        assert!(!changes_are_default(&[select(SORT_POSITION, 3)]));
        assert!(!changes_are_default(&[text(TAGS_POSITION, "x")]));
    }
}
