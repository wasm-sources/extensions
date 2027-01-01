use ext_common::api::{Filter, FilterChange};

const SORTS: &[(&str, &str)] = &[
    ("Newest", "newest"),
    ("Oldest", "oldest"),
    ("Most viewed", "most-viewed"),
    ("Highly rate", "rating"),
    ("Name A-Z", "a-z"),
    ("Name Z-A", "z-a"),
];

const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Completed", "1"),
    ("Releasing", "2"),
    ("On Hiatus", "3"),
];

const TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("One-Shot", "one-shot"),
    ("Dounjinshi", "dounjinshi"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

const YEARS: &[&str] = &[
    "2026", "2025", "2024", "2023", "2022", "2021", "2020", "2019",
];

const CHAPTER_COUNTS: &[(&str, &str)] = &[
    (">=0", "0"),
    (">=50", "50"),
    (">=100", "100"),
    (">=150", "150"),
    (">=200", "200"),
    (">=250", "250"),
];

pub(crate) const LATEST: usize = 0;
pub(crate) const POPULAR: usize = 2;

pub(crate) struct FilterState {
    sort: Option<usize>,
    status: usize,
    comic_type: usize,
    year: usize,
    chapter_count: Option<usize>,
}

impl FilterState {
    pub(crate) fn sort_only(sort: usize) -> Self {
        Self {
            sort: Some(sort),
            status: 0,
            comic_type: 0,
            year: 0,
            chapter_count: None,
        }
    }

    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: Some(LATEST),
            status: 0,
            comic_type: 0,
            year: 0,
            chapter_count: Some(0),
        };
        for change in changes {
            state.apply(change);
        }
        state
    }

    fn apply(&mut self, change: &FilterChange) {
        let index = change
            .select_state
            .and_then(|state| usize::try_from(state).ok());
        match change.position {
            0 => {
                if let Some(index) = index {
                    self.sort = Some(index);
                }
            }
            1 => {
                if let Some(index) = index {
                    self.status = index;
                }
            }
            2 => {
                if let Some(index) = index {
                    self.comic_type = index;
                }
            }
            3 => {
                if let Some(index) = index {
                    self.year = index;
                }
            }
            4 => {
                if let Some(index) = index {
                    self.chapter_count = Some(index);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn query_pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = Vec::new();
        if let Some((_, value)) = self.sort.and_then(|index| SORTS.get(index)) {
            pairs.push(("sort", (*value).to_owned()));
        }
        if self.status > 0
            && let Some((_, value)) = STATUSES.get(self.status)
        {
            pairs.push(("comic_status", (*value).to_owned()));
        }
        if self.comic_type > 0
            && let Some((_, value)) = TYPES.get(self.comic_type)
        {
            pairs.push(("category", (*value).to_owned()));
        }
        if self.year > 0
            && let Some(value) = YEARS.get(self.year - 1)
        {
            pairs.push(("year", (*value).to_owned()));
        }
        if let Some((_, value)) = self
            .chapter_count
            .and_then(|index| CHAPTER_COUNTS.get(index))
        {
            pairs.push(("min_chapter_count", (*value).to_owned()));
        }
        pairs
    }
}

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Sort by", SORTS.iter().map(|(label, _)| *label)),
        select("Status", STATUSES.iter().map(|(label, _)| *label)),
        select("Type", TYPES.iter().map(|(label, _)| *label)),
        select("Year", std::iter::once("All").chain(YEARS.iter().copied())),
        select("Chapters", CHAPTER_COUNTS.iter().map(|(label, _)| *label)),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

fn select<'a>(name: &str, values: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.map(ToOwned::to_owned).collect(),
        default: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_year_filter_lists_the_supported_years_newest_first() {
        let years: Vec<String> = std::iter::once("All")
            .chain(YEARS.iter().copied())
            .map(ToOwned::to_owned)
            .collect();
        assert_eq!(years.len(), 9);
        assert_eq!(*years.get(1).unwrap(), "2026");
        assert_eq!(*years.get(8).unwrap(), "2019");
    }

    #[test]
    fn defaults_match_the_full_filter_list() {
        let pairs = FilterState::from_changes(&[]).query_pairs();
        assert_eq!(
            pairs,
            vec![
                ("sort", "newest".to_owned()),
                ("min_chapter_count", "0".to_owned())
            ]
        );
    }

    #[test]
    fn a_sort_only_state_adds_no_chapter_count() {
        let pairs = FilterState::sort_only(POPULAR).query_pairs();
        assert_eq!(pairs, vec![("sort", "most-viewed".to_owned())]);
    }

    #[test]
    fn non_default_selects_add_their_parameters() {
        let changes = [
            FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                select_state: Some(1),
                ..FilterChange::default()
            },
        ];
        let pairs = FilterState::from_changes(&changes).query_pairs();
        assert_eq!(
            pairs,
            vec![
                ("sort", "newest".to_owned()),
                ("comic_status", "2".to_owned()),
                ("category", "manga".to_owned()),
                ("year", "2026".to_owned()),
                ("min_chapter_count", "0".to_owned()),
            ]
        );
    }
}
