use ext_common::api::{Filter, FilterChange};

const SORTS: &[(&str, &str)] = &[
    ("Latest updates", "latest"),
    ("Hot", "hot"),
    ("Popular", "popular"),
    ("Completed", "completed"),
    ("Coming soon", "upcoming"),
    ("Featured", "featured"),
    ("Top today", "top-day"),
    ("Top this week", "top-week"),
    ("Top this month", "top-month"),
];

const KINDS: &[(&str, &str)] = &[
    ("All", ""),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
    ("Adult", "adult"),
];

pub(crate) const POPULAR_SORT: &str = "popular";
const POPULAR_STATE: i32 = 2;

pub(crate) fn genre_name(slug: &str) -> String {
    slug.split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                format!("{}{}", first.to_uppercase(), chars.as_str())
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Search text ignores the filters. Coming soon, Featured and Top are single lists without genre"
                .to_owned(),
        },
        Filter::Select {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: POPULAR_STATE,
        },
        Filter::Header {
            name: "Genres load after the first visit".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Type ignores the sort and genre".to_owned(),
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: KINDS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

pub(crate) struct FilterState {
    sort: usize,
    kind: usize,
}

impl FilterState {
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: usize::try_from(POPULAR_STATE).unwrap_or(0),
            kind: 0,
        };
        for change in changes {
            let Some(value) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
            else {
                continue;
            };
            match change.position {
                1 => state.sort = value,
                5 => state.kind = value,
                _ => {}
            }
        }
        state
    }

    fn sort_slug(&self) -> &'static str {
        SORTS.get(self.sort).map_or(POPULAR_SORT, |(_, slug)| *slug)
    }

    fn kind_slug(&self) -> &'static str {
        KINDS.get(self.kind).map_or("", |(_, slug)| *slug)
    }

    pub(crate) fn list_params(&self) -> String {
        let kind = self.kind_slug();
        if !kind.is_empty() {
            return format!("kind={kind}");
        }
        format!("sort={}", self.sort_slug())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_names_come_from_the_slugs() {
        assert_eq!(genre_name("slice-of-life"), "Slice Of Life");
        assert_eq!(genre_name("action"), "Action");
    }

    #[test]
    fn the_default_list_ignores_the_genre() {
        assert_eq!(FilterState::from_changes(&[]).list_params(), "sort=popular");
    }

    #[test]
    fn the_kind_wins_over_the_sort_and_genre() {
        let changes = [
            FilterChange {
                position: 5,
                select_state: Some(4),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(0),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            FilterState::from_changes(&changes).list_params(),
            "kind=adult"
        );
    }

    #[test]
    fn the_recorded_filter_list_has_eight_entries() {
        let filters = filter_list();
        assert_eq!(filters.len(), 8);
        match filters.get(1).unwrap() {
            Filter::Select {
                values, default, ..
            } => {
                assert_eq!(values.len(), 9);
                assert_eq!(*default, 2);
            }
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
        match filters.get(5).unwrap() {
            Filter::Select { values, .. } => assert_eq!(values.len(), 5),
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
    }
}
