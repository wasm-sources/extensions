use ext_common::api::{Filter, FilterChange};

pub(crate) const TYPE_VALUES: &[&str] = &["All", "Illustrations", "Manga"];
const TYPE_PARAMS: &[Option<&str>] = &[None, Some("illust"), Some("manga")];
const TAGS_MODE_VALUES: &[&str] = &["Partial", "Full"];
const TAGS_MODE_PARAMS: &[&str] = &["s_tag", "s_tag_full"];
const RATING_VALUES: &[&str] = &["All", "All ages", "R-18"];
const RATING_PARAMS: &[Option<&str>] = &[None, Some("all"), Some("r18")];

pub(crate) const DEFAULT_TYPE: usize = 2;

#[derive(Debug, Clone)]
pub(crate) struct FilterState {
    pub type_index: usize,
    pub tags: String,
    pub tags_mode: usize,
    pub users: String,
    pub rating: usize,
    pub order_ascending: Option<bool>,
    pub date_before: String,
    pub date_after: String,
}

impl Default for FilterState {
    fn default() -> Self {
        Self {
            type_index: DEFAULT_TYPE,
            tags: String::new(),
            tags_mode: 0,
            users: String::new(),
            rating: 0,
            order_ascending: None,
            date_before: String::new(),
            date_after: String::new(),
        }
    }
}

impl FilterState {
    #[must_use]
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                1 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && index < TYPE_VALUES.len()
                    {
                        state.type_index = index;
                    }
                }
                2 => {
                    if let Some(value) = &change.text_state {
                        state.tags.clone_from(value);
                    }
                }
                3 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && index < TAGS_MODE_VALUES.len()
                    {
                        state.tags_mode = index;
                    }
                }
                4 => {
                    if let Some(value) = &change.text_state {
                        state.users.clone_from(value);
                    }
                }
                6 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && index < RATING_VALUES.len()
                    {
                        state.rating = index;
                    }
                }
                8 => {
                    if let Some(sort) = change.sort_state {
                        state.order_ascending = Some(sort.ascending);
                    }
                }
                9 => {
                    if let Some(value) = &change.text_state {
                        state.date_before.clone_from(value);
                    }
                }
                10 => {
                    if let Some(value) = &change.text_state {
                        state.date_after.clone_from(value);
                    }
                }
                _ => {}
            }
        }
        state
    }

    #[must_use]
    pub(crate) fn kind(&self) -> Option<&'static str> {
        TYPE_PARAMS.get(self.type_index).copied().flatten()
    }

    #[must_use]
    pub(crate) fn search_mode(&self) -> &'static str {
        TAGS_MODE_PARAMS
            .get(self.tags_mode)
            .copied()
            .unwrap_or("s_tag")
    }

    #[must_use]
    pub(crate) fn rating(&self) -> Option<&'static str> {
        RATING_PARAMS.get(self.rating).copied().flatten()
    }

    #[must_use]
    pub(crate) fn order(&self) -> Option<&'static str> {
        self.order_ascending.map(|_| "date")
    }

    #[must_use]
    pub(crate) fn key(&self, query: &str) -> String {
        format!(
            "{query}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
            self.type_index,
            self.tags,
            self.tags_mode,
            self.users,
            self.rating,
            self.order_ascending.is_some(),
            self.date_before,
            self.date_after
        )
    }

    #[must_use]
    pub(crate) fn tag_predicate(&self) -> Option<(bool, Vec<String>)> {
        if self.tags.trim().is_empty() {
            return None;
        }
        let tags: Vec<String> = self.tags.split(' ').map(str::to_owned).collect();
        Some((self.tags_mode != 0, tags))
    }

    #[must_use]
    pub(crate) fn user_predicate(&self) -> Option<Vec<String>> {
        if self.users.trim().is_empty() {
            return None;
        }
        Some(self.users.split(' ').map(str::to_owned).collect())
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Predicates {
    pub tags: Option<(bool, Vec<String>)>,
    pub users: Option<Vec<String>>,
}

impl Predicates {
    #[must_use]
    pub(crate) fn from_state(state: &FilterState) -> Self {
        Self {
            tags: state.tag_predicate(),
            users: state.user_predicate(),
        }
    }

    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.tags.is_none() && self.users.is_none()
    }

    #[must_use]
    pub(crate) fn matches(&self, illust: &crate::dto::Illust) -> bool {
        if let Some((full, tags)) = &self.tags {
            let has = match &illust.tags {
                Some(illust_tags) => {
                    if *full {
                        tags.iter().all(|tag| illust_tags.contains(tag))
                    } else {
                        illust_tags
                            .iter()
                            .any(|tag| tags.iter().any(|want| tag.contains(want)))
                    }
                }
                None => false,
            };
            if !has {
                return false;
            }
        }
        if let Some(users) = &self.users {
            let name = illust
                .author_details
                .as_ref()
                .and_then(|author| author.user_name.as_deref())
                .unwrap_or_default()
                .to_lowercase();
            if !users.iter().any(|user| name.contains(&user.to_lowercase())) {
                return false;
            }
        }
        true
    }
}

#[must_use]
pub(crate) fn build_filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Deeplinks supported in search: pixiv link, aid:123, user:123, sid:123".to_owned(),
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: TYPE_VALUES.iter().map(|value| (*value).to_owned()).collect(),
            default: i32::try_from(DEFAULT_TYPE).unwrap_or(2),
        },
        Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        },
        Filter::Select {
            name: "Tags mode".to_owned(),
            values: TAGS_MODE_VALUES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Text {
            name: "Users".to_owned(),
            default: String::new(),
        },
        Filter::Header {
            name: "The usersFilter filter acts as lookup when search query is blank (requires login via WebView)"
                .to_owned(),
        },
        Filter::Select {
            name: "Rating".to_owned(),
            values: RATING_VALUES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Header {
            name: "(the following are ignored when the users filter is in use)".to_owned(),
        },
        Filter::Sort {
            name: "Order".to_owned(),
            values: vec!["Date posted".to_owned()],
            default: None,
        },
        Filter::Text {
            name: "Posted before".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Posted after".to_owned(),
            default: String::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use ext_common::api::SortSelection;

    use super::*;

    #[test]
    fn reads_select_and_text_changes() {
        let changes = vec![
            FilterChange {
                position: 1,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                text_state: Some("cat".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 8,
                sort_state: Some(SortSelection {
                    index: 0,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
        ];
        let state = FilterState::from_changes(&changes);
        assert_eq!(state.kind(), Some("illust"));
        assert_eq!(state.tags, "cat");
        assert_eq!(state.order(), Some("date"));
    }

    #[test]
    fn defaults_match_the_original() {
        let state = FilterState::default();
        assert_eq!(state.kind(), Some("manga"));
        assert_eq!(state.search_mode(), "s_tag");
        assert_eq!(state.rating(), None);
        assert_eq!(state.order(), None);
        assert_ne!(state.key("love"), "");
    }

    #[test]
    fn predicates_follow_the_tags_mode() {
        let illust = crate::dto::Illust {
            tags: Some(vec!["cat girl".to_owned(), "art".to_owned()]),
            ..crate::dto::Illust::default()
        };
        let partial = Predicates {
            tags: Some((false, vec!["cat".to_owned()])),
            users: None,
        };
        assert!(partial.matches(&illust));
        let full = Predicates {
            tags: Some((true, vec!["cat".to_owned()])),
            users: None,
        };
        assert!(!full.matches(&illust));
    }
}
