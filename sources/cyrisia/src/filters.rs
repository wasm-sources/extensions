use std::cmp::Ordering;

use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::dto::Comic;

pub(crate) const POPULAR_SORT: i32 = 0;
pub(crate) const LATEST_SORT: i32 = 4;

const SORT_LABELS: &[&str] = &[
    "Popularity",
    "Views this week",
    "Views",
    "Bookmarks",
    "Last update",
    "Chapters",
    "Title",
];

const STATUS_LABELS: &[&str] = &["Any", "Ongoing", "Completed"];

pub(crate) fn filter_list(genres: Option<&[String]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORT_LABELS.iter().map(|s| (*s).to_owned()).collect(),
            default: Some(SortSelection {
                index: POPULAR_SORT,
                ascending: false,
            }),
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_LABELS.iter().map(|s| (*s).to_owned()).collect(),
            default: 0,
        },
    ];
    if let Some(genres) = genres {
        filters.push(Filter::Group {
            name: "Genres".to_owned(),
            filters: genres
                .iter()
                .map(|genre| Filter::TriState {
                    name: genre.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
    }
    filters
}

pub(crate) fn apply_and_sort(
    mut comics: Vec<Comic>,
    query: &str,
    filters: &[FilterChange],
    genres: Option<&[String]>,
    default_sort: i32,
) -> Vec<Comic> {
    let status_idx = filters
        .iter()
        .rev()
        .find(|c| c.position == 1)
        .and_then(|c| c.select_state)
        .and_then(|s| usize::try_from(s).ok())
        .unwrap_or(0);
    let mut genre_checks: Vec<(String, TriState)> = Vec::new();
    if let Some(genres) = genres {
        for change in filters {
            if change.position == 2
                && let Some(sub) = change.group_change.as_deref()
                && let Some(state) = sub.tri_state
                && state != TriState::Ignore
                && let Ok(idx) = usize::try_from(sub.position)
                && let Some(name) = genres.get(idx)
            {
                genre_checks.push((name.clone(), state));
            }
        }
    }
    comics.retain(|comic| {
        if !comic.matches(query) {
            return false;
        }
        if status_idx > 0
            && let Some(status) = STATUS_LABELS.get(status_idx)
            && !comic.has_status(status)
        {
            return false;
        }
        for (name, state) in &genre_checks {
            let include = *state == TriState::Include;
            if comic.has_genre(name) != include {
                return false;
            }
        }
        true
    });
    let sort_state = filters
        .iter()
        .rev()
        .find(|c| c.position == 0)
        .and_then(|c| c.sort_state)
        .unwrap_or(SortSelection {
            index: default_sort,
            ascending: false,
        });
    comics.sort_by(|a, b| {
        let ord = compare_comics(a, b, sort_state.index);
        if sort_state.ascending {
            ord
        } else {
            ord.reverse()
        }
    });
    comics
}

fn compare_comics(a: &Comic, b: &Comic, index: i32) -> Ordering {
    match index {
        0 => b.rank.cmp(&a.rank),
        1 => a.series.weekly_views.cmp(&b.series.weekly_views),
        2 => a.series.views.cmp(&b.series.views),
        3 => a.series.favorites.cmp(&b.series.favorites),
        4 => a.series.updated.cmp(&b.series.updated),
        5 => a.series.count.cmp(&b.series.count),
        6 => case_insensitive_cmp(&a.series.title(), &b.series.title()),
        _ => Ordering::Equal,
    }
}

fn case_insensitive_cmp(a: &str, b: &str) -> Ordering {
    for (ca, cb) in a.chars().zip(b.chars()) {
        if ca != cb {
            let ua = ca.to_uppercase().to_string();
            let ub = cb.to_uppercase().to_string();
            if ua != ub {
                let la = ua.to_lowercase();
                let lb = ub.to_lowercase();
                let ord = la.cmp(&lb);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
    a.len().cmp(&b.len())
}
