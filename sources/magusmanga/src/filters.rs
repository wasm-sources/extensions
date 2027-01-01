use ext_common::api::{Filter, FilterChange, SortSelection};

use crate::dto::GenreDto;

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const DEFAULT_SORT: usize = 1;
const SORT_POSITION: usize = 0;
const STATUS_POSITION: usize = 1;
const TYPE_POSITION: usize = 2;
const GENRE_POSITION: usize = 3;

const SORT_OPTIONS: &[(&str, &str); 4] = &[
    ("Latest", "latest"),
    ("Popular", "popular"),
    ("Newest", "newest"),
    ("Alphabetical", "alphabetical"),
];
const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Ongoing", Some("ONGOING")),
    ("Completed", Some("COMPLETED")),
    ("Hiatus", Some("HIATUS")),
    ("Cancelled", Some("CANCELLED")),
    ("Dropped", Some("DROPPED")),
    ("Mass released", Some("MASS_RELEASED")),
    ("Coming soon", Some("COMING_SOON")),
];
const TYPE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Manga", Some("MANGA")),
    ("Manhua", Some("MANHUA")),
    ("Manhwa", Some("MANHWA")),
];

pub(crate) struct Browse {
    pub sort: &'static str,
    pub order: &'static str,
    pub status: Option<&'static str>,
    pub kind: Option<&'static str>,
    pub genre: Option<String>,
}

impl Browse {
    pub(crate) fn with_sort(sort: &'static str) -> Self {
        Self {
            sort,
            order: "desc",
            status: None,
            kind: None,
            genre: None,
        }
    }

    pub(crate) fn from_changes(changes: &[FilterChange], genres: Option<&[GenreDto]>) -> Self {
        let (index, ascending) = sort_selection(changes);
        let (_, sort) = SORT_OPTIONS
            .get(index)
            .copied()
            .unwrap_or(SORT_OPTIONS[DEFAULT_SORT]);
        Self {
            sort,
            order: if ascending { "asc" } else { "desc" },
            status: option_value(changes, STATUS_POSITION, STATUS_OPTIONS),
            kind: option_value(changes, TYPE_POSITION, TYPE_OPTIONS),
            genre: genres.and_then(|genres| genre_value(changes, genres)),
        }
    }
}

pub(crate) fn filter_list(genres: Option<&[GenreDto]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: i32::try_from(DEFAULT_SORT).unwrap_or(0),
                ascending: false,
            }),
        },
        select("Status", STATUS_OPTIONS),
        select("Type", TYPE_OPTIONS),
    ];
    match genres {
        Some(genres) => filters.push(Filter::Select {
            name: "Genre".to_owned(),
            values: std::iter::once("All".to_owned())
                .chain(genres.iter().map(|genre| genre.name.clone()))
                .collect(),
            default: 0,
        }),
        None => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ]),
    }
    filters
}

fn select(name: &str, options: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn sort_selection(changes: &[FilterChange]) -> (usize, bool) {
    changes
        .iter()
        .find(|change| position(change) == Some(SORT_POSITION))
        .and_then(|change| change.sort_state.as_ref())
        .and_then(|selection| {
            usize::try_from(selection.index)
                .ok()
                .map(|index| (index, selection.ascending))
        })
        .unwrap_or((DEFAULT_SORT, false))
}

fn option_value(
    changes: &[FilterChange],
    at: usize,
    options: &[(&str, Option<&'static str>)],
) -> Option<&'static str> {
    let index = select_index(changes, at)?;
    options.get(index).and_then(|(_, value)| *value)
}

fn genre_value(changes: &[FilterChange], genres: &[GenreDto]) -> Option<String> {
    let index = select_index(changes, GENRE_POSITION)?;
    let genre = index.checked_sub(1).and_then(|index| genres.get(index))?;
    Some(genre.slug.clone())
}

fn select_index(changes: &[FilterChange], at: usize) -> Option<usize> {
    changes
        .iter()
        .filter(|change| position(change) == Some(at))
        .find_map(|change| {
            change
                .select_state
                .and_then(|index| usize::try_from(index).ok())
        })
}

fn position(change: &FilterChange) -> Option<usize> {
    usize::try_from(change.position).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select_change(position: i32, index: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(index),
            check_box_state: None,
            sort_state: None,
            ..FilterChange::default()
        }
    }

    #[test]
    fn status_and_type_skip_the_all_option() {
        let changes = [select_change(1, 0), select_change(2, 3)];
        let browse = Browse::from_changes(&changes, None);
        assert_eq!(browse.status, None);
        assert_eq!(browse.kind, Some("MANHWA"));
    }

    #[test]
    fn genre_positions_follow_the_all_option() {
        let genres = [GenreDto {
            name: "Romance".to_owned(),
            slug: "romance".to_owned(),
        }];
        let changes = [select_change(3, 1)];
        let browse = Browse::from_changes(&changes, Some(&genres));
        assert_eq!(browse.genre.as_deref(), Some("romance"));
        assert_eq!(
            Browse::from_changes(&[select_change(3, 0)], Some(&genres)).genre,
            None
        );
    }

    #[test]
    fn missing_sort_falls_back_to_popular_descending() {
        let browse = Browse::from_changes(&[], None);
        assert_eq!((browse.sort, browse.order), ("popular", "desc"));
    }
}
