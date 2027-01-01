use ext_common::api::{Filter, FilterChange, TriState};

use crate::sites::Site;

const SORTS: [&str; 4] = ["title", "views", "latest_upload", "chapter_count"];

pub(crate) struct FilterQuery {
    pub author: String,
    pub artist: String,
    pub status: String,
    pub sort: String,
    pub categories: String,
}

#[must_use]
pub(crate) fn build_filters(site: &Site) -> Vec<Filter> {
    let category_filters = site
        .categories
        .iter()
        .map(|name| Filter::TriState {
            name: name.clone(),
            default: TriState::Ignore,
        })
        .collect();
    vec![
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Artist".to_owned(),
            default: String::new(),
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: site.statuses.clone(),
            default: 0,
        },
        Filter::Sort {
            name: "Sort".to_owned(),
            values: site.orders.clone(),
            default: None,
        },
        Filter::Group {
            name: "Categories".to_owned(),
            filters: category_filters,
        },
    ]
}

#[must_use]
pub(crate) fn parse_filter_changes(site: &Site, changes: &[FilterChange]) -> FilterQuery {
    let mut author = String::new();
    let mut artist = String::new();
    let mut status_index = 0usize;
    let mut sort = String::new();
    let mut category_states = vec![TriState::Ignore; site.categories.len()];

    for change in changes {
        match change.position {
            0 => {
                if let Some(text) = &change.text_state {
                    author.clone_from(text);
                }
            }
            1 => {
                if let Some(text) = &change.text_state {
                    artist.clone_from(text);
                }
            }
            2 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && idx < site.statuses.len()
                {
                    status_index = idx;
                }
            }
            3 => {
                if let Some(selection) = change.sort_state
                    && let Ok(idx) = usize::try_from(selection.index)
                    && let Some(key) = SORTS.get(idx)
                {
                    sort = if selection.ascending {
                        (*key).to_owned()
                    } else {
                        format!("-{key}")
                    };
                }
            }
            4 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Ok(pos) = usize::try_from(inner.position)
                    && let Some(slot) = category_states.get_mut(pos)
                    && let Some(state) = inner.tri_state
                {
                    *slot = state;
                }
            }
            _ => {}
        }
    }

    let status = site.statuses.get(status_index).cloned().unwrap_or_default();
    let categories = site
        .categories
        .iter()
        .zip(category_states)
        .filter_map(|(name, state)| match state {
            TriState::Include => Some(name.clone()),
            TriState::Exclude => Some(format!("-{name}")),
            TriState::Ignore => None,
        })
        .collect::<Vec<_>>()
        .join(",");

    FilterQuery {
        author,
        artist,
        status,
        sort,
        categories,
    }
}

#[cfg(test)]
mod tests {
    use ext_common::api::SortSelection;

    use super::*;
    use crate::sites;

    #[test]
    fn defaults_match_kotlin_uri_filters() {
        let site = sites::site("arcrelight").unwrap();
        let query = parse_filter_changes(&site, &[]);
        assert_eq!(query.author, "");
        assert_eq!(query.artist, "");
        assert_eq!(query.status, "Any");
        assert_eq!(query.sort, "");
        assert_eq!(query.categories, "");
    }

    #[test]
    fn applies_sort_status_and_tristate_categories() {
        let site = sites::site("arcrelight").unwrap();
        let changes = vec![
            FilterChange {
                position: 0,
                text_state: Some("MAGES.".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                sort_state: Some(SortSelection {
                    index: 2,
                    ascending: false,
                }),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                group_change: Some(Box::new(FilterChange {
                    position: 3,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let query = parse_filter_changes(&site, &changes);
        assert_eq!(query.author, "MAGES.");
        assert_eq!(query.status, "Ongoing");
        assert_eq!(query.sort, "-latest_upload");
        assert_eq!(query.categories, "4-Koma,-Comedy");
    }
}
