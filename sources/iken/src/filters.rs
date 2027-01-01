use ext_common::api::{Filter, FilterChange};

use crate::dto::Genre;
use crate::i18n::strings;

pub(crate) const STATUS_KEY: &str = "seriesStatus";
pub(crate) const TYPE_KEY: &str = "seriesType";
pub(crate) const SORT_KEY: &str = "orderBy";
pub(crate) const SORT_DIRECTION_KEY: &str = "orderDirection";
pub(crate) const GENRE_KEY: &str = "genreIds";

pub(crate) const STATUS_VALUES: &[&str] = &[
    "",
    "ONGOING",
    "COMPLETED",
    "CANCELLED",
    "DROPPED",
    "COMING_SOON",
    "MASS_RELEASED",
];

pub(crate) const TYPE_VALUES: &[&str] = &["", "MANGA", "MANHUA", "MANHWA", "RUSSIAN", "SPANISH"];

pub(crate) const SORT_VALUES: &[&str] = &[
    "lastChapterAddedAt",
    "totalViews",
    "createdAt",
    "chaptersCount",
    "postTitle",
];

pub(crate) const SORT_DIRECTION_VALUES: &[&str] = &["desc", "asc"];

pub(crate) struct SearchParams {
    pub status: &'static str,
    pub series_type: &'static str,
    pub sort: &'static str,
    pub sort_direction: &'static str,
    pub genre_indices: Vec<usize>,
}

#[must_use]
pub(crate) fn build_filters(lang: &str, cached_genres: Option<&[Genre]>) -> Vec<Filter> {
    let text = strings(lang);
    let mut filters = vec![
        Filter::Select {
            name: text.status_filter_title.to_owned(),
            values: vec![
                text.status_filter_all.to_owned(),
                text.status_filter_ongoing.to_owned(),
                text.status_filter_completed.to_owned(),
                text.status_filter_canceled.to_owned(),
                text.status_filter_dropped.to_owned(),
                text.status_filter_coming_soon.to_owned(),
                text.status_filter_mass_released.to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: text.type_filter_title.to_owned(),
            values: vec![
                text.type_filter_all.to_owned(),
                text.type_filter_manga.to_owned(),
                text.type_filter_manhua.to_owned(),
                text.type_filter_manhwa.to_owned(),
                text.type_filter_russian.to_owned(),
                text.type_filter_spanish.to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: text.sort_by_title.to_owned(),
            values: vec![
                text.sort_by_last_chapter.to_owned(),
                text.sort_by_views.to_owned(),
                text.sort_by_added_date.to_owned(),
                text.sort_by_chapters_count.to_owned(),
                text.sort_by_alphabetical.to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: text.sort_direction_title.to_owned(),
            values: vec![
                text.sort_direction_descending.to_owned(),
                text.sort_direction_ascending.to_owned(),
            ],
            default: 0,
        },
    ];

    match cached_genres {
        None => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: text.filter_fetch_hint.to_owned(),
            });
        }
        Some(genres) if !genres.is_empty() => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: text.genre_filter_header.to_owned(),
            });
            filters.push(Filter::Group {
                name: text.genre_filter_title.to_owned(),
                filters: genres
                    .iter()
                    .map(|genre| Filter::CheckBox {
                        name: genre.name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        }
        Some(_) => {}
    }

    filters
}

#[must_use]
pub(crate) fn parse_search_params(changes: &[FilterChange]) -> SearchParams {
    let mut status_idx = 0usize;
    let mut type_idx = 0usize;
    let mut sort_idx = 0usize;
    let mut dir_idx = 0usize;
    let mut genre_indices = Vec::new();

    for change in changes {
        match change.position {
            0 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    status_idx = idx;
                }
            }
            1 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    type_idx = idx;
                }
            }
            2 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    sort_idx = idx;
                }
            }
            3 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    dir_idx = idx;
                }
            }
            6 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Ok(pos) = usize::try_from(inner.position)
                {
                    match inner.check_box_state {
                        Some(true) => {
                            if !genre_indices.contains(&pos) {
                                genre_indices.push(pos);
                            }
                        }
                        Some(false) => {
                            genre_indices.retain(|&existing| existing != pos);
                        }
                        None => {}
                    }
                }
            }
            _ => {}
        }
    }

    SearchParams {
        status: STATUS_VALUES.get(status_idx).copied().unwrap_or(""),
        series_type: TYPE_VALUES.get(type_idx).copied().unwrap_or(""),
        sort: SORT_VALUES
            .get(sort_idx)
            .copied()
            .unwrap_or("lastChapterAddedAt"),
        sort_direction: SORT_DIRECTION_VALUES
            .get(dir_idx)
            .copied()
            .unwrap_or("desc"),
        genre_indices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_search_params_applies_select_and_genre_changes() {
        let changes = vec![
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 6,
                group_change: Some(Box::new(FilterChange {
                    position: 2,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let parsed = parse_search_params(&changes);
        assert_eq!(parsed.status, "ONGOING");
        assert_eq!(parsed.series_type, "");
        assert_eq!(parsed.sort, "totalViews");
        assert_eq!(parsed.sort_direction, "desc");
        assert_eq!(parsed.genre_indices, vec![2]);
    }
}
