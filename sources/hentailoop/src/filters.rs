use ext_common::api::{Filter, FilterChange, SourceError, TriState};
use serde::Deserialize;

use crate::dto::{CheckboxValues, FilterValue, PagesValues, SearchRequest, SpecialFilter};

const SORTS: &[(&str, &str); 4] = &[
    ("Views", "views"),
    ("Date", "date"),
    ("Likes", "likes"),
    ("Dislikes", "dislikes"),
];

const TRI_GROUPS: &[(usize, &str, &str)] = &[
    (3, "Tags", "tag"),
    (4, "Parodies", "parodies"),
    (5, "Artists", "artists"),
    (6, "Characters", "characters"),
    (7, "Circles", "circles"),
    (8, "Conventions", "conventions"),
    (9, "Languages", "languages"),
];

const DEFAULT_MIN_PAGES: &str = "0";
const DEFAULT_MAX_PAGES: &str = "2000";

#[derive(Deserialize)]
pub(crate) struct SourceFilters {
    pub artists: Vec<SourceFilter>,
    pub characters: Vec<SourceFilter>,
    pub circles: Vec<SourceFilter>,
    pub conventions: Vec<SourceFilter>,
    pub genres: Vec<SourceFilter>,
    pub languages: Vec<SourceFilter>,
    pub parodies: Vec<SourceFilter>,
    pub releases: Vec<SourceFilter>,
    pub tags: Vec<SourceFilter>,
}

#[derive(Deserialize)]
pub(crate) struct SourceFilter {
    pub id: i32,
    pub name: String,
    pub slug: String,
}

pub(crate) fn load() -> Result<SourceFilters, SourceError> {
    serde_json::from_str(include_str!("filters.json"))
        .map_err(|error| SourceError::Other(error.to_string()))
}

impl SourceFilters {
    pub(crate) fn build(&self) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Release".to_owned(),
                values: std::iter::once(String::new())
                    .chain(self.releases.iter().map(|release| release.name.clone()))
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Genre".to_owned(),
                filters: self
                    .genres
                    .iter()
                    .map(|genre| Filter::CheckBox {
                        name: genre.name.clone(),
                        default: false,
                    })
                    .collect(),
            },
        ];
        filters.extend(TRI_GROUPS.iter().map(|(index, name, _)| {
            Filter::Group {
                name: (*name).to_owned(),
                filters: self
                    .group(*index)
                    .iter()
                    .map(|option| Filter::TriState {
                        name: option.name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            }
        }));
        filters.push(Filter::Text {
            name: "Minimum Pages".to_owned(),
            default: DEFAULT_MIN_PAGES.to_owned(),
        });
        filters.push(Filter::Text {
            name: "Maximum Pages".to_owned(),
            default: DEFAULT_MAX_PAGES.to_owned(),
        });
        filters.push(Filter::CheckBox {
            name: "Only Uncensored".to_owned(),
            default: false,
        });
        filters
    }

    fn group(&self, position: usize) -> &[SourceFilter] {
        match position {
            3 => &self.tags,
            4 => &self.parodies,
            5 => &self.artists,
            6 => &self.characters,
            7 => &self.circles,
            8 => &self.conventions,
            9 => &self.languages,
            _ => &[],
        }
    }
}

pub(crate) struct FilterState<'a> {
    data: &'a SourceFilters,
    sort: usize,
    release: usize,
    genres: Vec<bool>,
    tri: Vec<Vec<TriState>>,
    min_pages: String,
    max_pages: String,
    uncensored: bool,
}

impl<'a> FilterState<'a> {
    pub(crate) fn new(data: &'a SourceFilters, changes: &[FilterChange]) -> Self {
        let mut state = Self {
            data,
            sort: 0,
            release: 0,
            genres: vec![false; data.genres.len()],
            tri: TRI_GROUPS
                .iter()
                .map(|(index, _, _)| vec![TriState::Ignore; data.group(*index).len()])
                .collect(),
            min_pages: DEFAULT_MIN_PAGES.to_owned(),
            max_pages: DEFAULT_MAX_PAGES.to_owned(),
            uncensored: false,
        };
        for change in changes {
            state.apply(change);
        }
        state
    }

    fn apply(&mut self, change: &FilterChange) {
        match usize::try_from(change.position).unwrap_or_default() {
            0 => self.sort = select_index(change, SORTS.len(), self.sort),
            1 => {
                self.release = select_index(change, self.data.releases.len() + 1, self.release);
            }
            2 => apply_checkbox_group(&mut self.genres, change),
            3..=9 => {
                let position = usize::try_from(change.position).unwrap_or_default();
                let slot = TRI_GROUPS
                    .iter()
                    .position(|(index, _, _)| *index == position);
                if let Some(slot) = slot
                    && let Some(inner) = change.group_change.as_deref()
                    && let Some(target) = self.tri.get_mut(slot)
                {
                    apply_tri_group(target, inner);
                }
            }
            10 => {
                if let Some(text) = &change.text_state {
                    self.min_pages.clone_from(text);
                }
            }
            11 => {
                if let Some(text) = &change.text_state {
                    self.max_pages.clone_from(text);
                }
            }
            12 => {
                if let Some(value) = change.check_box_state {
                    self.uncensored = value;
                }
            }
            _ => {}
        }
    }

    fn group_checked(&self, slot: usize) -> Vec<&SourceFilter> {
        let Some((index, _, _)) = TRI_GROUPS.get(slot) else {
            return Vec::new();
        };
        let options = self.data.group(*index);
        options
            .iter()
            .zip(self.tri.get(slot).into_iter().flatten())
            .filter(|(_, state)| **state == TriState::Include)
            .map(|(option, _)| option)
            .collect()
    }

    fn group_excluded(&self, slot: usize) -> Vec<&SourceFilter> {
        let Some((index, _, _)) = TRI_GROUPS.get(slot) else {
            return Vec::new();
        };
        let options = self.data.group(*index);
        options
            .iter()
            .zip(self.tri.get(slot).into_iter().flatten())
            .filter(|(_, state)| **state == TriState::Exclude)
            .map(|(option, _)| option)
            .collect()
    }

    fn genre_checked(&self) -> Vec<&SourceFilter> {
        self.data
            .genres
            .iter()
            .zip(&self.genres)
            .filter(|(_, checked)| **checked)
            .map(|(genre, _)| genre)
            .collect()
    }

    pub(crate) fn active_filter(&self) -> Result<Option<(String, Option<String>)>, SourceError> {
        let mut active: Option<(String, Option<String>)> = None;
        if self.release != 0 {
            let Some(release) = self.data.releases.get(self.release - 1) else {
                return Ok(None);
            };
            if active.is_some() {
                return Ok(None);
            }
            active = Some(("releases".to_owned(), Some(release.slug.clone())));
        }
        let genres = self.genre_checked();
        match genres.len() {
            0 => {}
            1 => {
                if active.is_some() {
                    return Ok(None);
                }
                let Some(genre) = genres.first() else {
                    return Ok(None);
                };
                active = Some(("genres".to_owned(), Some(genre.slug.clone())));
            }
            _ => return Ok(None),
        }
        for (slot, _, directory) in TRI_GROUPS {
            let included = self.group_checked(*slot);
            let excluded = self.group_excluded(*slot);
            match (included.len(), excluded.len()) {
                (1, 0) => {
                    if active.is_some() {
                        return Ok(None);
                    }
                    let Some(filter) = included.first() else {
                        return Ok(None);
                    };
                    active = Some(((*directory).to_owned(), Some(filter.slug.clone())));
                }
                (0, 0) => {}
                _ => return Ok(None),
            }
        }
        if self.min_pages()? != 0 || self.max_pages()? != 2000 || self.uncensored {
            return Ok(None);
        }
        Ok(Some(active.unwrap_or_else(|| ("manga".to_owned(), None))))
    }

    fn min_pages(&self) -> Result<i32, SourceError> {
        page_count(&self.min_pages)
    }

    fn max_pages(&self) -> Result<i32, SourceError> {
        page_count(&self.max_pages)
    }

    pub(crate) fn sort(&self) -> &'static str {
        SORTS.get(self.sort).map_or(SORTS[0].1, |(_, value)| *value)
    }

    pub(crate) fn search_request(&self, query: &str) -> Result<String, SourceError> {
        let request = SearchRequest {
            query: query.trim().to_owned(),
            filters: vec![
                values("manga-genres", &self.genre_checked(), "in"),
                values("post_tag", &self.group_checked(0), "in"),
                values("post_tag", &self.group_excluded(0), "ex"),
                values("manga-parodies", &self.group_checked(1), "in"),
                values("manga-parodies", &self.group_excluded(1), "ex"),
                values("manga-artists", &self.group_checked(2), "in"),
                values("manga-artists", &self.group_excluded(2), "ex"),
                values("manga-characters", &self.group_checked(3), "in"),
                values("manga-characters", &self.group_excluded(3), "ex"),
                values("manga-circles", &self.group_checked(4), "in"),
                values("manga-circles", &self.group_excluded(4), "ex"),
                empty_values("manga-collections", "in"),
                empty_values("manga-collections", "ex"),
                values("manga-conventions", &self.group_checked(5), "in"),
                values("manga-conventions", &self.group_excluded(5), "ex"),
                values("manga-languages", &self.group_checked(6), "in"),
                values("manga-languages", &self.group_excluded(6), "ex"),
            ],
            special_filters: vec![
                SpecialFilter::Year {
                    year_operator: "in".to_owned(),
                    year_value: self
                        .data
                        .releases
                        .get(self.release.saturating_sub(1))
                        .filter(|_| self.release != 0)
                        .map_or_else(String::new, |release| release.slug.clone()),
                },
                SpecialFilter::Pages {
                    values: PagesValues {
                        min: self.min_pages()?,
                        max: self.max_pages()?,
                    },
                },
                SpecialFilter::Checkbox {
                    values: CheckboxValues {
                        purpose: "uncensored-filter".to_owned(),
                        checked: self.uncensored,
                    },
                },
                SpecialFilter::Checkbox {
                    values: CheckboxValues {
                        purpose: "unread-filter".to_owned(),
                        checked: false,
                    },
                },
            ],
            sorting: self.sort().to_owned(),
        };
        serde_json::to_string(&request).map_err(|error| SourceError::Other(error.to_string()))
    }
}

fn select_index(change: &FilterChange, len: usize, fallback: usize) -> usize {
    change
        .select_state
        .and_then(|index| usize::try_from(index).ok())
        .filter(|index| *index < len)
        .unwrap_or(fallback)
}

fn apply_checkbox_group(target: &mut [bool], change: &FilterChange) {
    if let Some(inner) = change.group_change.as_deref()
        && let (Some(value), Ok(position)) =
            (inner.check_box_state, usize::try_from(inner.position))
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn apply_tri_group(target: &mut [TriState], inner: &FilterChange) {
    if let (Some(value), Ok(position)) = (inner.tri_state, usize::try_from(inner.position))
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn page_count(text: &str) -> Result<i32, SourceError> {
    match text.parse::<i32>() {
        Ok(count) if count >= 0 => Ok(count),
        _ => Err(SourceError::Other(
            "Page Count must be a positive integer".to_owned(),
        )),
    }
}

fn values(name: &str, options: &[&SourceFilter], operator: &str) -> FilterValue {
    FilterValue {
        name: name.to_owned(),
        filter_values: options.iter().map(|option| option.id.to_string()).collect(),
        operator: operator.to_owned(),
    }
}

fn empty_values(name: &str, operator: &str) -> FilterValue {
    FilterValue {
        name: name.to_owned(),
        filter_values: Vec::new(),
        operator: operator.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{FilterState, load, page_count};

    #[test]
    fn filter_list_keeps_the_source_order() {
        let data = load().unwrap();
        let filters = data.build();
        assert_eq!(filters.len(), 13);
        assert_eq!(
            data.releases.first().map(|release| release.name.as_str()),
            Some("2015")
        );
    }

    #[test]
    fn page_counts_must_be_non_negative() {
        assert_eq!(page_count("0").unwrap(), 0);
        assert!(page_count("-1").is_err());
        assert!(page_count("many").is_err());
    }

    #[test]
    fn default_filters_browse_the_manga_directory() {
        let data = load().unwrap();
        let state = FilterState::new(&data, &[]);
        let active = state.active_filter().unwrap().unwrap();
        assert_eq!(active.0, "manga");
        assert_eq!(active.1, None);
        assert_eq!(state.sort(), "views");
    }

    #[test]
    fn sort_change_picks_the_requested_order() {
        let data = load().unwrap();
        let change = ext_common::api::FilterChange {
            position: 0,
            select_state: Some(2),
            ..ext_common::api::FilterChange::default()
        };
        let state = FilterState::new(&data, &[change]);
        assert_eq!(state.sort(), "likes");
    }
}
