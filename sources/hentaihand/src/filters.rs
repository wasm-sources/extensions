use ext_common::api::{Filter, FilterChange};

pub(crate) const SORT_PAIRS: &[(&str, &str)] = &[
    ("Upload Date", "uploaded_at"),
    ("Title", "title"),
    ("Pages", "pages"),
    ("Favorites", "favorites"),
    ("Popularity", "popularity"),
];

pub(crate) const ORDER_PAIRS: &[(&str, &str)] = &[("Descending", "desc"), ("Ascending", "asc")];

pub(crate) const DURATION_PAIRS: &[(&str, &str)] = &[
    ("Today", "day"),
    ("This Week", "week"),
    ("This Month", "month"),
    ("This Year", "year"),
    ("All Time", "all"),
];

pub(crate) const ATTRIBUTE_PAIRS: &[(&str, &str)] = &[
    ("Translated", "translated"),
    ("Speechless", "speechless"),
    ("Rewritten", "rewritten"),
];

pub(crate) const STATUS_PAIRS: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Complete", "complete"),
    ("On Hold", "onhold"),
    ("Canceled", "canceled"),
];

pub(crate) const LOOKUP_FILTERS: &[(&str, &str, &str)] = &[
    ("Categories", "categories", "category"),
    ("Tags", "tags", "tag"),
    ("Artists", "artists", "artist"),
    ("Groups", "groups", "group"),
    ("Characters", "characters", "character"),
    ("Parodies", "parodies", "parody"),
    ("Other Languages", "languages", "language"),
];

#[derive(Default)]
pub(crate) struct SearchFilters {
    pub sort: usize,
    pub order: usize,
    pub duration: usize,
    pub lookups: [String; 7],
    pub attributes: [bool; 3],
    pub statuses: [bool; 4],
}

impl SearchFilters {
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                0 => {
                    if let Some(idx) = change.select_state
                        && let Ok(u) = usize::try_from(idx)
                        && u < SORT_PAIRS.len()
                    {
                        state.sort = u;
                    }
                }
                1 => {
                    if let Some(idx) = change.select_state
                        && let Ok(u) = usize::try_from(idx)
                        && u < ORDER_PAIRS.len()
                    {
                        state.order = u;
                    }
                }
                2 => {
                    if let Some(idx) = change.select_state
                        && let Ok(u) = usize::try_from(idx)
                        && u < DURATION_PAIRS.len()
                    {
                        state.duration = u;
                    }
                }
                4..=10 => {
                    if let Some(text) = &change.text_state
                        && let Ok(idx) = usize::try_from(change.position - 4)
                        && let Some(slot) = state.lookups.get_mut(idx)
                    {
                        slot.clone_from(text);
                    }
                }
                11 => {
                    if let Some(item) = &change.group_change
                        && let Ok(idx) = usize::try_from(item.position)
                        && idx < state.attributes.len()
                        && let Some(val) = item.check_box_state
                        && let Some(slot) = state.attributes.get_mut(idx)
                    {
                        *slot = val;
                    }
                }
                12 => {
                    if let Some(item) = &change.group_change
                        && let Ok(idx) = usize::try_from(item.position)
                        && idx < state.statuses.len()
                        && let Some(val) = item.check_box_state
                        && let Some(slot) = state.statuses.get_mut(idx)
                    {
                        *slot = val;
                    }
                }
                _ => {}
            }
        }
        state
    }

    pub(crate) fn has_lookup_state(&self) -> bool {
        self.lookups.iter().any(|s| !s.trim().is_empty())
    }
}

pub(crate) fn build_filter_list() -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Sort By".to_owned(),
            values: SORT_PAIRS.iter().map(|(k, _)| (*k).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Order By".to_owned(),
            values: ORDER_PAIRS.iter().map(|(k, _)| (*k).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Duration".to_owned(),
            values: DURATION_PAIRS
                .iter()
                .map(|(k, _)| (*k).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Header {
            name: "Separate terms with commas (,)".to_owned(),
        },
    ];
    for (name, _, _) in LOOKUP_FILTERS {
        filters.push(Filter::Text {
            name: (*name).to_owned(),
            default: String::new(),
        });
    }
    filters.push(Filter::Group {
        name: "Attributes".to_owned(),
        filters: ATTRIBUTE_PAIRS
            .iter()
            .map(|(k, _)| Filter::CheckBox {
                name: (*k).to_owned(),
                default: false,
            })
            .collect(),
    });
    filters.push(Filter::Group {
        name: "Status".to_owned(),
        filters: STATUS_PAIRS
            .iter()
            .map(|(k, _)| Filter::CheckBox {
                name: (*k).to_owned(),
                default: false,
            })
            .collect(),
    });
    filters
}
