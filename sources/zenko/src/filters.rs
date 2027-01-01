use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::settings::Settings;
use crate::tables::{AGE, CATEGORIES, GENRES, SORT, TAGS, TITLE_STATUSES, TRANSLATION_STATUSES};

const SORT_POSITION: i32 = 0;
const CATEGORY_POSITION: i32 = 1;
const STATUS_POSITION: i32 = 2;
const TRANSLATION_POSITION: i32 = 3;
const AGE_POSITION: i32 = 4;
const GENRE_POSITION: i32 = 5;
const TAG_POSITION: i32 = 6;
const YEAR_POSITION: i32 = 7;

const DEFAULT_SORT: SortSelection = SortSelection {
    index: 2,
    ascending: false,
};

fn bool_group(name: &str, table: &[(&str, &str)], checked: &[String]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: table
            .iter()
            .map(|(label, value)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: checked.iter().any(|selected| selected == value),
            })
            .collect(),
    }
}

fn tri_group(name: &str, table: &[(&str, &str)], excluded: &[String]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: table
            .iter()
            .map(|(label, value)| Filter::TriState {
                name: (*label).to_owned(),
                default: if excluded.iter().any(|selected| selected == value) {
                    TriState::Exclude
                } else {
                    TriState::Ignore
                },
            })
            .collect(),
    }
}

pub(crate) fn build(settings: &Settings) -> Vec<Filter> {
    let hidden = settings.categories();
    let age = settings.age();
    let genres = settings.genres();
    let categories = if hidden.is_empty() {
        Vec::new()
    } else {
        CATEGORIES
            .iter()
            .filter(|(_, value)| !hidden.iter().any(|hidden| hidden == value))
            .map(|(_, value)| (*value).to_owned())
            .collect()
    };
    vec![
        Filter::Sort {
            name: "Сортувати за".to_owned(),
            values: SORT.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(DEFAULT_SORT),
        },
        bool_group("Категорії", CATEGORIES, &categories),
        bool_group("Статус тайтлу", TITLE_STATUSES, &[]),
        bool_group("Статус перекладу", TRANSLATION_STATUSES, &[]),
        bool_group("Вікові обмеження", AGE, &age),
        tri_group("Жанри", GENRES, &genres),
        tri_group("Теги", TAGS, &[]),
        Filter::Group {
            name: "Дата виходу".to_owned(),
            filters: vec![
                Filter::Text {
                    name: "Від".to_owned(),
                    default: String::new(),
                },
                Filter::Text {
                    name: "До".to_owned(),
                    default: String::new(),
                },
            ],
        },
    ]
}

pub(crate) struct State {
    pub sort: SortSelection,
    categories: Vec<bool>,
    statuses: Vec<bool>,
    translations: Vec<bool>,
    age: Vec<bool>,
    genres: Vec<TriState>,
    tags: Vec<TriState>,
    year_from: String,
    year_to: String,
}

fn apply_bool(flags: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let (Some(value), Ok(position)) = (inner.check_box_state, usize::try_from(inner.position))
        && let Some(flag) = flags.get_mut(position)
    {
        *flag = value;
    }
}

fn apply_tri(flags: &mut [TriState], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let (Some(value), Ok(position)) = (inner.tri_state, usize::try_from(inner.position))
        && let Some(flag) = flags.get_mut(position)
    {
        *flag = value;
    }
}

fn checked(table: &[(&str, &str)], flags: &[bool]) -> Option<String> {
    let values: Vec<&str> = table
        .iter()
        .zip(flags)
        .filter(|(_, flag)| **flag)
        .map(|((_, value), _)| *value)
        .filter(|value| !value.is_empty())
        .collect();
    (!values.is_empty()).then(|| values.join(","))
}

fn split(table: &[(&str, &str)], flags: &[TriState], wanted: TriState) -> Option<String> {
    let values: Vec<&str> = table
        .iter()
        .zip(flags)
        .filter(|(_, flag)| **flag == wanted)
        .map(|((_, value), _)| *value)
        .collect();
    (!values.is_empty()).then(|| values.join(","))
}

impl State {
    pub(crate) fn new(settings: &Settings, changes: &[FilterChange]) -> Self {
        let hidden = settings.categories();
        let age = settings.age();
        let genres = settings.genres();
        let mut state = Self {
            sort: DEFAULT_SORT,
            categories: CATEGORIES
                .iter()
                .map(|(_, value)| {
                    !hidden.is_empty() && !hidden.iter().any(|hidden| hidden == value)
                })
                .collect(),
            statuses: vec![false; TITLE_STATUSES.len()],
            translations: vec![false; TRANSLATION_STATUSES.len()],
            age: AGE
                .iter()
                .map(|(_, value)| age.iter().any(|selected| selected == value))
                .collect(),
            genres: GENRES
                .iter()
                .map(|(_, value)| {
                    if genres.iter().any(|selected| selected == value) {
                        TriState::Exclude
                    } else {
                        TriState::Ignore
                    }
                })
                .collect(),
            tags: vec![TriState::Ignore; TAGS.len()],
            year_from: String::new(),
            year_to: String::new(),
        };
        for change in changes {
            match change.position {
                SORT_POSITION => {
                    if let Some(sort) = change.sort_state {
                        state.sort = sort;
                    }
                }
                CATEGORY_POSITION => apply_bool(&mut state.categories, change),
                STATUS_POSITION => apply_bool(&mut state.statuses, change),
                TRANSLATION_POSITION => apply_bool(&mut state.translations, change),
                AGE_POSITION => apply_bool(&mut state.age, change),
                GENRE_POSITION => apply_tri(&mut state.genres, change),
                TAG_POSITION => apply_tri(&mut state.tags, change),
                YEAR_POSITION => {
                    if let Some(inner) = change.group_change.as_deref()
                        && let Some(text) = inner.text_state.clone()
                    {
                        match inner.position {
                            0 => state.year_from = text,
                            1 => state.year_to = text,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        state
    }

    pub(crate) fn sort_value(&self) -> &'static str {
        usize::try_from(self.sort.index)
            .ok()
            .and_then(|index| SORT.get(index))
            .map_or("viewsCount", |(_, value)| *value)
    }

    pub(crate) fn order(&self) -> &'static str {
        if self.sort.ascending { "ASC" } else { "DESC" }
    }

    pub(crate) fn categories(&self) -> Option<String> {
        checked(CATEGORIES, &self.categories)
    }

    pub(crate) fn statuses(&self) -> Option<String> {
        checked(TITLE_STATUSES, &self.statuses)
    }

    pub(crate) fn translations(&self) -> Option<String> {
        checked(TRANSLATION_STATUSES, &self.translations)
    }

    pub(crate) fn age(&self) -> Option<String> {
        checked(AGE, &self.age)
    }

    pub(crate) fn genres(&self) -> Option<String> {
        split(GENRES, &self.genres, TriState::Include)
    }

    pub(crate) fn excluded_genres(&self) -> Option<String> {
        split(GENRES, &self.genres, TriState::Exclude)
    }

    pub(crate) fn tags(&self) -> Option<String> {
        split(TAGS, &self.tags, TriState::Include)
    }

    pub(crate) fn excluded_tags(&self) -> Option<String> {
        split(TAGS, &self.tags, TriState::Exclude)
    }

    pub(crate) fn year_from(&self) -> Option<&str> {
        Some(self.year_from.as_str()).filter(|value| !value.trim().is_empty())
    }

    pub(crate) fn year_to(&self) -> Option<&str> {
        Some(self.year_to.as_str()).filter(|value| !value.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filters_match_the_original() {
        let settings = Settings::default();
        let filters = build(&settings);
        assert_eq!(filters.len(), 8);
        let Filter::Sort { default, .. } = filters.first().unwrap() else {
            panic!("first filter is the sort");
        };
        assert_eq!(default.map(|sort| sort.index), Some(2));
        let Filter::Group { filters: cats, .. } = filters.get(1).unwrap() else {
            panic!("second filter is the category group");
        };
        assert_eq!(cats.len(), 8);
        match cats.get(6).unwrap() {
            Filter::CheckBox { default, .. } => assert!(!default),
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("category entries are checkboxes"),
        }
        match cats.first().unwrap() {
            Filter::CheckBox { default, .. } => assert!(default),
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("category entries are checkboxes"),
        }
    }

    #[test]
    fn the_default_search_url_keeps_every_visible_category() {
        let state = State::new(&Settings::default(), &[]);
        assert_eq!(state.sort_value(), "viewsCount");
        assert_eq!(state.order(), "DESC");
        assert_eq!(
            state.categories().as_deref(),
            Some("MANGA_UA,MANGA,MANHVA,MANHUA,WESTERN_COMICS,COMICS,OTHER")
        );
        assert_eq!(state.age(), None);
        assert_eq!(state.excluded_genres(), None);
    }

    #[test]
    fn sort_changes_pick_the_option() {
        let change = FilterChange {
            position: SORT_POSITION,
            sort_state: Some(SortSelection {
                index: 4,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        let state = State::new(&Settings::default(), &[change]);
        assert_eq!(state.sort_value(), "lastChapterCreatedAt");
        assert_eq!(state.order(), "ASC");
    }

    #[test]
    fn group_changes_flip_the_selected_entries() {
        let change = FilterChange {
            position: CATEGORY_POSITION,
            group_change: Some(Box::new(FilterChange {
                position: 6,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let state = State::new(&Settings::default(), &[change]);
        assert_eq!(
            state.categories().as_deref(),
            Some("MANGA_UA,MANGA,MANHVA,MANHUA,WESTERN_COMICS,COMICS,RANOBE,OTHER")
        );
    }

    #[test]
    fn hidden_genres_become_exclusions() {
        let settings = Settings::default();
        settings.set_genres(vec!["Драма".to_owned()]);
        let state = State::new(&settings, &[]);
        assert_eq!(state.excluded_genres().as_deref(), Some("Драма"));
        assert_eq!(state.genres(), None);
    }
}
