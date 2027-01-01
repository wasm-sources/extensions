use std::cmp::Ordering;

use ext_common::api::{Filter, FilterChange, SortSelection};

use crate::dto::SeriesCard;

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";
pub(crate) const LATEST: usize = 0;
pub(crate) const POPULAR: usize = 1;

const SORT_POSITION: usize = 0;
const SORT_OPTIONS: [&str; 4] = ["Latest", "Popular", "Rating", "A-Z"];
const MATCH_OPTIONS: [&str; 2] = ["All picked", "Any picked"];
const MATCH_ALL: usize = 0;

#[derive(Clone, Default)]
pub(crate) struct FilterData {
    pub genres: Vec<FilterOption>,
    pub demographics: Vec<FilterOption>,
    pub tags: Vec<FilterOption>,
    pub statuses: Vec<FilterOption>,
    pub authors: Vec<FilterOption>,
    pub artists: Vec<FilterOption>,
}

#[derive(Clone)]
pub(crate) struct FilterOption {
    pub name: String,
    pub slug: String,
}

struct Layout {
    genres: Option<usize>,
    demographics: Option<usize>,
    tags: Option<usize>,
    matching: usize,
    status: Option<usize>,
    author: Option<usize>,
    artist: Option<usize>,
}

impl Layout {
    fn for_data(data: Option<&FilterData>) -> Self {
        let Some(data) = data else {
            return Self {
                genres: None,
                demographics: None,
                tags: None,
                matching: 1,
                status: None,
                author: None,
                artist: None,
            };
        };
        let mut next = SORT_POSITION + 1;
        let mut take = || {
            let position = next;
            next += 1;
            position
        };
        Self {
            genres: Some(take()),
            demographics: (!data.demographics.is_empty()).then(&mut take),
            tags: Some(take()),
            matching: take(),
            status: Some(take()),
            author: Some(take()),
            artist: Some(take()),
        }
    }
}

pub(crate) struct Criteria {
    query: String,
    sort: usize,
    ascending: bool,
    genres: Vec<String>,
    tags: Vec<String>,
    match_all: bool,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
}

impl Criteria {
    pub(crate) fn from_changes(
        query: &str,
        changes: &[FilterChange],
        data: Option<&FilterData>,
    ) -> Self {
        let layout = Layout::for_data(data);
        let mut criteria = Self {
            query: query.trim().to_lowercase(),
            sort: POPULAR,
            ascending: false,
            genres: Vec::new(),
            tags: Vec::new(),
            match_all: true,
            status: None,
            author: None,
            artist: None,
        };
        for change in changes {
            let Ok(position) = usize::try_from(change.position) else {
                continue;
            };
            if position == SORT_POSITION {
                if let Some(sort) = change.sort_state.as_ref() {
                    criteria.sort = usize::try_from(sort.index).unwrap_or(POPULAR);
                    criteria.ascending = sort.ascending;
                }
            } else if position == layout.matching
                && let Some(index) = select_index(change)
            {
                criteria.match_all = index == MATCH_ALL;
            }
        }
        if let (Some(at), Some(data)) = (layout.genres, data) {
            criteria.genres = group_selected(changes, at, &data.genres);
            if let Some(at) = layout.demographics {
                criteria
                    .genres
                    .extend(group_selected(changes, at, &data.demographics));
            }
        }
        if let (Some(at), Some(data)) = (layout.tags, data) {
            criteria.tags = group_selected(changes, at, &data.tags);
        }
        criteria.status = select_slug(
            changes,
            layout.status,
            data.map(|data| data.statuses.as_slice()),
        );
        criteria.author = select_slug(
            changes,
            layout.author,
            data.map(|data| data.authors.as_slice()),
        );
        criteria.artist = select_slug(
            changes,
            layout.artist,
            data.map(|data| data.artists.as_slice()),
        );
        criteria
    }

    #[must_use]
    pub(crate) fn with_sort(mut self, sort: usize) -> Self {
        self.sort = sort;
        self
    }

    pub(crate) fn apply(&self, cards: Vec<SeriesCard>) -> Vec<SeriesCard> {
        let mut matched: Vec<SeriesCard> = cards
            .into_iter()
            .filter(|card| self.matches(card))
            .collect();
        matched.sort_by(|a, b| self.compare(a, b));
        if self.ascending {
            matched.reverse();
        }
        matched
    }

    fn matches(&self, card: &SeriesCard) -> bool {
        card.search.contains(&self.query)
            && matches_list(&self.genres, &card.genres, self.match_all)
            && matches_list(&self.tags, &card.tags, self.match_all)
            && self
                .status
                .as_ref()
                .is_none_or(|status| *status == card.status)
            && self
                .author
                .as_ref()
                .is_none_or(|author| card.authors.contains(author))
            && self
                .artist
                .as_ref()
                .is_none_or(|artist| card.artists.contains(artist))
    }

    fn compare(&self, a: &SeriesCard, b: &SeriesCard) -> Ordering {
        match self.sort {
            1 => b.views.cmp(&a.views),
            2 => b
                .rating
                .total_cmp(&a.rating)
                .then_with(|| b.ratings.cmp(&a.ratings)),
            3 => b.title.cmp(&a.title),
            _ => b.updated.cmp(&a.updated),
        }
    }
}

fn matches_list(selected: &[String], values: &[String], match_all: bool) -> bool {
    selected.is_empty()
        || if match_all {
            selected.iter().all(|slug| values.contains(slug))
        } else {
            selected.iter().any(|slug| values.contains(slug))
        }
}

pub(crate) fn filter_list(data: Option<&FilterData>) -> Vec<Filter> {
    let sort = Filter::Sort {
        name: "Sort".to_owned(),
        values: SORT_OPTIONS
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: Some(SortSelection {
            index: i32::try_from(POPULAR).unwrap_or(0),
            ascending: false,
        }),
    };
    let matching = Filter::Select {
        name: "Show series with".to_owned(),
        values: MATCH_OPTIONS
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    };
    let Some(data) = data else {
        return vec![
            sort,
            matching,
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ];
    };
    let mut filters = vec![sort, group("Genres", &data.genres)];
    if !data.demographics.is_empty() {
        filters.push(group("Demographic", &data.demographics));
    }
    filters.extend([
        group("Tags", &data.tags),
        matching,
        select("Status", "Any", &data.statuses),
        select("Author", "Any author", &data.authors),
        select("Artist", "Any artist", &data.artists),
    ]);
    filters
}

fn group(name: &str, options: &[FilterOption]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|option| Filter::CheckBox {
                name: option.name.clone(),
                default: false,
            })
            .collect(),
    }
}

fn select(name: &str, any: &str, options: &[FilterOption]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: std::iter::once(any.to_owned())
            .chain(options.iter().map(|option| option.name.clone()))
            .collect(),
        default: 0,
    }
}

fn select_index(change: &FilterChange) -> Option<usize> {
    change
        .select_state
        .and_then(|index| usize::try_from(index).ok())
}

fn group_selected(changes: &[FilterChange], at: usize, options: &[FilterOption]) -> Vec<String> {
    let mut checked = vec![false; options.len()];
    for change in changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(at))
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let (Ok(index), Some(state)) = (usize::try_from(inner.position), inner.check_box_state)
        else {
            continue;
        };
        if let Some(slot) = checked.get_mut(index) {
            *slot = state;
        }
    }
    options
        .iter()
        .zip(checked)
        .filter(|(_, state)| *state)
        .map(|(option, _)| option.slug.clone())
        .collect()
}

fn select_slug(
    changes: &[FilterChange],
    at: Option<usize>,
    options: Option<&[FilterOption]>,
) -> Option<String> {
    let at = at?;
    let options = options?;
    let index = changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(at))
        .find_map(select_index)?;
    index
        .checked_sub(1)
        .and_then(|index| options.get(index))
        .map(|option| option.slug.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(name: &str, slug: &str) -> FilterOption {
        FilterOption {
            name: name.to_owned(),
            slug: slug.to_owned(),
        }
    }

    #[test]
    fn without_filter_data_only_sort_and_match_are_served_with_a_hint() {
        let filters = filter_list(None);
        assert_eq!(filters.len(), 4);
        assert!(matches!(*filters.get(1).unwrap(), Filter::Select { .. }));
        assert!(matches!(*filters.get(3).unwrap(), Filter::Header { .. }));
    }

    #[test]
    fn matching_lists_require_all_or_any() {
        let values = vec!["drama".to_owned(), "romance".to_owned()];
        let wanted = vec!["drama".to_owned(), "comedy".to_owned()];
        assert!(!matches_list(&wanted, &values, true));
        assert!(matches_list(&wanted, &values, false));
        assert!(matches_list(&[], &values, true));
    }

    #[test]
    fn group_selection_follows_the_last_state_per_checkbox() {
        let options = vec![option("Drama", "drama"), option("Romance", "romance")];
        let change = |index: i32, state: bool| FilterChange {
            position: 1,
            group_change: Some(Box::new(FilterChange {
                position: index,
                check_box_state: Some(state),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let changes = vec![change(0, true), change(1, true), change(0, false)];
        assert_eq!(group_selected(&changes, 1, &options), vec!["romance"]);
    }
}
