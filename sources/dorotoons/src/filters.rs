use ext_common::api::{Filter, FilterChange};

pub(crate) struct SelectSpec {
    pub name: &'static str,
    pub param: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}

pub(crate) const SORT: SelectSpec = SelectSpec {
    name: "Sort by",
    param: "sort",
    options: &[
        ("Recently updated", ""),
        ("Most read", "popular"),
        ("Top rated", "rated"),
        ("Newly added", "newest"),
        ("A to Z", "title"),
        ("Most chapters", "chapters"),
        ("Most followed", "followed"),
    ],
};

pub(crate) const KIND: SelectSpec = SelectSpec {
    name: "Type",
    param: "kind",
    options: &[
        ("Any type", ""),
        ("Manhwa", "manhwa"),
        ("Manhua", "manhua"),
        ("Manga", "manga"),
        ("Webtoon", "webtoon"),
    ],
};

pub(crate) const STATUS: SelectSpec = SelectSpec {
    name: "Status",
    param: "status",
    options: &[
        ("Any status", ""),
        ("Ongoing", "ongoing"),
        ("Completed", "completed"),
        ("Hiatus", "hiatus"),
        ("Dropped", "dropped"),
    ],
};

pub(crate) const DAY: SelectSpec = SelectSpec {
    name: "New chapters on",
    param: "day",
    options: &[
        ("Any day", ""),
        ("Monday", "mon"),
        ("Tuesday", "tue"),
        ("Wednesday", "wed"),
        ("Thursday", "thu"),
        ("Friday", "fri"),
        ("Saturday", "sat"),
        ("Sunday", "sun"),
    ],
};

pub(crate) const RATING: SelectSpec = SelectSpec {
    name: "Rating",
    param: "minrate",
    options: &[
        ("Any rating", ""),
        ("★ 3 and up", "3"),
        ("★ 3.5 and up", "3.5"),
        ("★ 4 and up", "4"),
        ("★ 4.5 and up", "4.5"),
    ],
};

pub(crate) const LENGTH: SelectSpec = SelectSpec {
    name: "Length",
    param: "minch",
    options: &[
        ("Any length", ""),
        ("10+ chapters", "10"),
        ("30+ chapters", "30"),
        ("50+ chapters", "50"),
        ("100+ chapters", "100"),
    ],
};

pub(crate) const YEAR_HEADER: &str = "Released between (years)";

#[derive(Default)]
pub(crate) struct Filters {
    sort: usize,
    kind: usize,
    status: usize,
    day: usize,
    rating: usize,
    length: usize,
    from: String,
    to: String,
}

impl Filters {
    pub(crate) fn apply(&mut self, changes: &[FilterChange]) {
        for change in changes {
            match change.position {
                0 => self.sort = select(change, SORT.options.len()).unwrap_or(self.sort),
                1 => self.kind = select(change, KIND.options.len()).unwrap_or(self.kind),
                2 => self.status = select(change, STATUS.options.len()).unwrap_or(self.status),
                3 => self.day = select(change, DAY.options.len()).unwrap_or(self.day),
                4 => self.rating = select(change, RATING.options.len()).unwrap_or(self.rating),
                5 => self.length = select(change, LENGTH.options.len()).unwrap_or(self.length),
                7 => {
                    if let Some(text) = &change.text_state {
                        self.from.clone_from(text);
                    }
                }
                8 => {
                    if let Some(text) = &change.text_state {
                        self.to.clone_from(text);
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn params(&self) -> Vec<(&'static str, String)> {
        let mut params = Vec::new();
        for (spec, index) in [
            (&SORT, self.sort),
            (&KIND, self.kind),
            (&STATUS, self.status),
            (&DAY, self.day),
            (&RATING, self.rating),
            (&LENGTH, self.length),
        ] {
            if let Some((_, value)) = spec
                .options
                .get(index)
                .filter(|(_, value)| !value.is_empty())
            {
                params.push((spec.param, (*value).to_owned()));
            }
        }
        for (param, text) in [("from", &self.from), ("to", &self.to)] {
            if let Ok(year) = text.trim().parse::<u32>() {
                params.push((param, year.to_string()));
            }
        }
        params
    }
}

fn select(change: &FilterChange, len: usize) -> Option<usize> {
    change
        .select_state
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < len)
}

pub(crate) fn filter_list() -> Vec<Filter> {
    let mut filters = Vec::new();
    for spec in [&SORT, &KIND, &STATUS, &DAY, &RATING, &LENGTH] {
        filters.push(Filter::Select {
            name: spec.name.to_owned(),
            values: spec
                .options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
    }
    filters.push(Filter::Header {
        name: YEAR_HEADER.to_owned(),
    });
    filters.push(Filter::Text {
        name: "From".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Text {
        name: "To".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.push(Filter::Header {
        name: "Tap 'Reset' to load filters".to_owned(),
    });
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_select_changes_to_query_params() {
        let mut filters = Filters::default();
        filters.apply(&[FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }]);
        assert_eq!(filters.params(), vec![("sort", "popular".to_owned())]);
    }

    #[test]
    fn keeps_only_numeric_years() {
        let mut filters = Filters::default();
        filters.apply(&[
            FilterChange {
                position: 7,
                text_state: Some(" 2020 ".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 8,
                text_state: Some("soon".to_owned()),
                ..FilterChange::default()
            },
        ]);
        assert_eq!(filters.params(), vec![("from", "2020".to_owned())]);
    }

    #[test]
    fn ignores_out_of_range_and_unknown_positions() {
        let mut filters = Filters::default();
        filters.apply(&[
            FilterChange {
                position: 0,
                select_state: Some(99),
                ..FilterChange::default()
            },
            FilterChange {
                position: 6,
                select_state: Some(2),
                ..FilterChange::default()
            },
        ]);
        assert_eq!(filters.params().len(), 0);
    }

    #[test]
    fn labels_match_the_select_options() {
        let filters = filter_list();
        assert!(matches!(
            filters.first().unwrap(),
            Filter::Select { name, .. } if name == "Sort by"
        ));
        assert_eq!(filters.len(), 11);
    }
}
