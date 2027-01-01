use ext_common::api::{Filter, FilterChange};

use crate::prefs::{DEFAULT_CATEGORY, Prefs};

const MODES: [(&str, &str); 2] = [("Pools", "pools.json"), ("Tags", "posts.json")];
const ORDERS: [(&str, &str); 4] = [
    ("Recently Updated", "updated_at"),
    ("Most Posts", "post_count"),
    ("Name (A-Z)", "name"),
    ("Newest First", "created_at"),
];
const ORDER_TAGS: [(&str, &str); 7] = [
    ("Default", ""),
    ("Newest", "id_desc"),
    ("Oldest", "id"),
    ("Score", "score"),
    ("Hot", "hot"),
    ("Favorites", "favcount"),
    ("Random", "random"),
];
const DATES: [(&str, &str); 5] = [
    ("All Time", ""),
    ("Day", "day"),
    ("Week", "week"),
    ("Month", "month"),
    ("Year", "year"),
];
const CATEGORIES: [(&str, &str); 3] = [
    ("Any", ""),
    ("Series", "series"),
    ("Collection", "collection"),
];

const POOL_DESCRIPTION: i32 = 1;
const POOL_ORDER: i32 = 2;
const POOL_CATEGORY: i32 = 3;
const POOL_ACTIVE_ONLY: i32 = 4;
const TAG_ORDER: i32 = 1;
const TAG_DATE: i32 = 2;
const TAG_TAGS: i32 = 3;
const TAG_FIRST_PAGE: i32 = 6;
const TAG_END_PAGE: i32 = 7;

fn select(name: &str, values: &[(&str, &str)], default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(default).unwrap_or(0),
    }
}

fn header(name: &str) -> Filter {
    Filter::Header {
        name: name.to_owned(),
    }
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

#[must_use]
pub(crate) fn default_mode_index(mode: &str) -> usize {
    match mode {
        "tags" => 1,
        _ => 0,
    }
}

#[must_use]
pub(crate) fn default_category_index(category: &str) -> usize {
    match category {
        "series" => 1,
        "collection" => 2,
        _ => 0,
    }
}

#[must_use]
pub(crate) fn default_order_index(order: &str) -> usize {
    match order {
        "post_count" => 1,
        "name" => 2,
        "created_at" => 3,
        _ => 0,
    }
}

fn value_of(values: &'static [(&'static str, &'static str)], index: usize) -> &'static str {
    values.get(index).map_or("", |(_, value)| *value)
}

#[must_use]
pub(crate) fn build_filter_list(category_pref: &str) -> Vec<Filter> {
    let category = if category_pref.is_empty() {
        DEFAULT_CATEGORY
    } else {
        category_pref
    };
    vec![
        header(
            "Note: You will need to be logged into E621 via WebView to see certain posts (e.g., 'No Image')",
        ),
        select("Search Mode", &MODES, 0),
        separator(),
        Filter::Group {
            name: "Pool Search Options".to_owned(),
            filters: vec![
                header("(Pools Search Mode only)"),
                Filter::Text {
                    name: "Description contains".to_owned(),
                    default: String::new(),
                },
                select("Order by", &ORDERS, 0),
                select("Category", &CATEGORIES, default_category_index(category)),
                Filter::CheckBox {
                    name: "Active pools only".to_owned(),
                    default: false,
                },
            ],
        },
        separator(),
        Filter::Group {
            name: "Tag Search Options".to_owned(),
            filters: vec![
                header("(Tags Search Mode only)"),
                select("Order by", &ORDER_TAGS, 0),
                select("Filter Date by", &DATES, 0),
                Filter::Text {
                    name: "Space Separated Tags".to_owned(),
                    default: String::new(),
                },
                header("e.g.,  `anthro  -mammal  order:random  date:month  score:>100`"),
                header("Negative tags may not filter everything"),
                Filter::CheckBox {
                    name: "Search tags by first pages".to_owned(),
                    default: false,
                },
                Filter::CheckBox {
                    name: "Search tags by end pages".to_owned(),
                    default: false,
                },
                header(
                    "Warning: will filter out pools that don't use the `first_page` or `end_page` tags.",
                ),
            ],
        },
    ]
}

#[derive(Debug, Clone)]
pub(crate) struct Selection {
    pub mode: usize,
    pub category: usize,
    pub order: usize,
    pub tags: String,
    pub description: String,
    pub active_only: bool,
    pub order_tag: usize,
    pub date: usize,
    pub first_page: bool,
    pub end_page: bool,
}

impl Selection {
    fn apply(&mut self, change: &FilterChange) {
        match change.position {
            1 => {
                if let Some(index) = index(change) {
                    self.mode = index;
                }
            }
            3 => {
                if let Some(group) = change.group_change.as_deref() {
                    match group.position {
                        POOL_DESCRIPTION => {
                            if let Some(value) = &group.text_state {
                                self.description.clone_from(value);
                            }
                        }
                        POOL_ORDER => {
                            if let Some(index) = index(group) {
                                self.order = index;
                            }
                        }
                        POOL_CATEGORY => {
                            if let Some(index) = index(group) {
                                self.category = index;
                            }
                        }
                        POOL_ACTIVE_ONLY => {
                            if let Some(value) = group.check_box_state {
                                self.active_only = value;
                            }
                        }
                        _ => {}
                    }
                }
            }
            5 => {
                if let Some(group) = change.group_change.as_deref() {
                    match group.position {
                        TAG_ORDER => {
                            if let Some(index) = index(group) {
                                self.order_tag = index;
                            }
                        }
                        TAG_DATE => {
                            if let Some(index) = index(group) {
                                self.date = index;
                            }
                        }
                        TAG_TAGS => {
                            if let Some(value) = &group.text_state {
                                self.tags.clone_from(value);
                            }
                        }
                        TAG_FIRST_PAGE => {
                            if let Some(value) = group.check_box_state {
                                self.first_page = value;
                            }
                        }
                        TAG_END_PAGE => {
                            if let Some(value) = group.check_box_state {
                                self.end_page = value;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn from_changes(changes: &[FilterChange], category_pref: &str) -> Self {
        let mut selection = Self {
            mode: 0,
            category: default_category_index(category_pref),
            order: 0,
            tags: String::new(),
            description: String::new(),
            active_only: false,
            order_tag: 0,
            date: 0,
            first_page: false,
            end_page: false,
        };
        for change in changes {
            selection.apply(change);
        }
        selection
    }

    #[must_use]
    pub(crate) fn popular(prefs: &Prefs) -> Self {
        Self {
            mode: default_mode_index(prefs.search_mode()),
            category: default_category_index(&prefs.category),
            order: default_order_index("post_count"),
            tags: prefs.popular_mode.clone(),
            description: String::new(),
            active_only: false,
            order_tag: 0,
            date: 0,
            first_page: false,
            end_page: false,
        }
    }

    #[must_use]
    pub(crate) fn latest(prefs: &Prefs) -> Self {
        Self {
            mode: default_mode_index(prefs.search_mode()),
            category: default_category_index(&prefs.category),
            order: default_order_index("created_at"),
            tags: format!("order:id_desc score:>={}", prefs.score_thresh_query()),
            description: String::new(),
            active_only: false,
            order_tag: 0,
            date: 0,
            first_page: false,
            end_page: false,
        }
    }

    #[must_use]
    pub(crate) fn mode_path(&self) -> &'static str {
        value_of(&MODES, self.mode)
    }

    #[must_use]
    pub(crate) fn category_value(&self) -> &'static str {
        value_of(&CATEGORIES, self.category)
    }

    #[must_use]
    pub(crate) fn order_value(&self) -> &'static str {
        value_of(&ORDERS, self.order)
    }

    #[must_use]
    pub(crate) fn order_tag_value(&self) -> &'static str {
        value_of(&ORDER_TAGS, self.order_tag)
    }

    #[must_use]
    pub(crate) fn date_value(&self) -> &'static str {
        value_of(&DATES, self.date)
    }
}

fn index(change: &FilterChange) -> Option<usize> {
    change
        .select_state
        .and_then(|value| usize::try_from(value).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(position: i32, inner: FilterChange) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(inner)),
            ..FilterChange::default()
        }
    }

    #[test]
    fn reads_group_changes() {
        let changes = vec![
            FilterChange {
                position: 1,
                select_state: Some(1),
                ..FilterChange::default()
            },
            group(
                3,
                FilterChange {
                    position: POOL_ACTIVE_ONLY,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                },
            ),
            group(
                5,
                FilterChange {
                    position: TAG_TAGS,
                    text_state: Some(" cat ".to_owned()),
                    ..FilterChange::default()
                },
            ),
        ];
        let selection = Selection::from_changes(&changes, "series");
        assert_eq!(selection.mode_path(), "posts.json");
        assert!(selection.active_only);
        assert_eq!(selection.tags, " cat ");
        assert_eq!(selection.category_value(), "series");
    }

    #[test]
    fn defaults_match_the_original() {
        let prefs = Prefs::default();
        let popular = Selection::popular(&prefs);
        assert_eq!(popular.mode_path(), "posts.json");
        assert_eq!(popular.order_value(), "post_count");
        assert_eq!(popular.tags, "order:score date:year");
        let latest = Selection::latest(&prefs);
        assert_eq!(latest.order_value(), "created_at");
        assert_eq!(latest.tags, "order:id_desc score:>=20");
    }
}
