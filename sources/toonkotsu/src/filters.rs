use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::dto::FilterTagDto;

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Best match", "relevance"),
    ("Most read", "follows"),
    ("Top rated", "rating"),
    ("Latest chapter", "updated"),
    ("Recently added", "added"),
    ("A-Z", "title"),
    ("Newest first", "year"),
];

pub(crate) const ORIGINS: &[(&str, &str)] = &[
    ("Manga", "ja"),
    ("Manhwa", "ko"),
    ("Manhua", "zh"),
    ("Comics", "en"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
];

pub(crate) const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
    ("None", "none"),
];

pub(crate) const RATINGS: &[(&str, &str)] = &[
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
    ("Pornographic", "pornographic"),
];

pub(crate) const CHAPTER_COUNTS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("Up to 30", Some("-30")),
    ("30 to 100", Some("30-100")),
    ("100 to 200", Some("100-200")),
    ("200 or more", Some("200-")),
];

const TAG_GROUPS: &[(&str, &str)] = &[
    ("genre", "Genres"),
    ("format", "Format"),
    ("theme", "Themes"),
    ("content", "Content tags"),
];

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn grouped_tags(tags: &[FilterTagDto]) -> Vec<(&'static str, Vec<&FilterTagDto>)> {
    TAG_GROUPS
        .iter()
        .filter_map(|(key, label)| {
            let group: Vec<&FilterTagDto> = tags.iter().filter(|tag| tag.group == *key).collect();
            (!group.is_empty()).then_some((*label, group))
        })
        .collect()
}

pub(crate) fn build_filter_list(tags: Option<&[FilterTagDto]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Sort {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        checkbox_group("Type", ORIGINS),
        checkbox_group("Status", STATUSES),
        checkbox_group("Demographic", DEMOGRAPHICS),
        checkbox_group("Content rating", RATINGS),
    ];

    if let Some(all_tags) = tags {
        let groups = grouped_tags(all_tags);
        let has_tags = !groups.is_empty();
        for (label, group) in groups {
            filters.push(Filter::Group {
                name: label.to_owned(),
                filters: group
                    .into_iter()
                    .map(|tag| Filter::TriState {
                        name: tag.name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
        }
        if has_tags {
            filters.push(Filter::Select {
                name: "Included tags match".to_owned(),
                values: vec!["All".to_owned(), "Any".to_owned()],
                default: 0,
            });
        }
    }

    filters.push(Filter::Text {
        name: "Year from".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Text {
        name: "Year to".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Select {
        name: "Chapters".to_owned(),
        values: CHAPTER_COUNTS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });

    if tags.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }

    filters
}

enum FilterSlot<'a> {
    Sort,
    CheckBoxGroup {
        param: &'static str,
        options: &'static [(&'static str, &'static str)],
    },
    TagGroup(Vec<&'a FilterTagDto>),
    TagMode,
    Number(&'static str),
    ChapterCount,
}

fn filter_slots(tags: Option<&[FilterTagDto]>) -> Vec<FilterSlot<'_>> {
    let mut slots = vec![
        FilterSlot::Sort,
        FilterSlot::CheckBoxGroup {
            param: "origin",
            options: ORIGINS,
        },
        FilterSlot::CheckBoxGroup {
            param: "status",
            options: STATUSES,
        },
        FilterSlot::CheckBoxGroup {
            param: "demographic",
            options: DEMOGRAPHICS,
        },
        FilterSlot::CheckBoxGroup {
            param: "rating",
            options: RATINGS,
        },
    ];
    if let Some(all_tags) = tags {
        let groups = grouped_tags(all_tags);
        let has_tags = !groups.is_empty();
        for (_, group) in groups {
            slots.push(FilterSlot::TagGroup(group));
        }
        if has_tags {
            slots.push(FilterSlot::TagMode);
        }
    }
    slots.push(FilterSlot::Number("from"));
    slots.push(FilterSlot::Number("to"));
    slots.push(FilterSlot::ChapterCount);
    slots
}

struct FilterState {
    sort: SortSelection,
    checkbox_states: Vec<Vec<bool>>,
    tag_states: Vec<Vec<TriState>>,
    tag_mode: i32,
    year_from: String,
    year_to: String,
    chapter_count: usize,
}

impl FilterState {
    fn from_slots(slots: &[FilterSlot<'_>], filters: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: SortSelection {
                index: 0,
                ascending: false,
            },
            checkbox_states: slots
                .iter()
                .map(|slot| match slot {
                    FilterSlot::CheckBoxGroup { options, .. } => vec![false; options.len()],
                    FilterSlot::Sort
                    | FilterSlot::TagGroup(_)
                    | FilterSlot::TagMode
                    | FilterSlot::Number(_)
                    | FilterSlot::ChapterCount => Vec::new(),
                })
                .collect(),
            tag_states: slots
                .iter()
                .map(|slot| match slot {
                    FilterSlot::TagGroup(group) => vec![TriState::Ignore; group.len()],
                    FilterSlot::Sort
                    | FilterSlot::CheckBoxGroup { .. }
                    | FilterSlot::TagMode
                    | FilterSlot::Number(_)
                    | FilterSlot::ChapterCount => Vec::new(),
                })
                .collect(),
            tag_mode: 0,
            year_from: String::new(),
            year_to: String::new(),
            chapter_count: 0,
        };
        for change in filters {
            state.apply(slots, change);
        }
        state
    }

    fn apply(&mut self, slots: &[FilterSlot<'_>], change: &FilterChange) {
        let Ok(pos) = usize::try_from(change.position) else {
            return;
        };
        let Some(slot) = slots.get(pos) else {
            return;
        };
        match slot {
            FilterSlot::Sort => {
                if let Some(selection) = change.sort_state {
                    self.sort = selection;
                }
            }
            FilterSlot::CheckBoxGroup { .. } => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(checked) = inner.check_box_state
                    && let Ok(idx) = usize::try_from(inner.position)
                    && let Some(flag) = self
                        .checkbox_states
                        .get_mut(pos)
                        .and_then(|group| group.get_mut(idx))
                {
                    *flag = checked;
                }
            }
            FilterSlot::TagGroup(_) => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(val) = inner.tri_state
                    && let Ok(idx) = usize::try_from(inner.position)
                    && let Some(slot_state) = self
                        .tag_states
                        .get_mut(pos)
                        .and_then(|group| group.get_mut(idx))
                {
                    *slot_state = val;
                }
            }
            FilterSlot::TagMode => {
                if let Some(val) = change.select_state {
                    self.tag_mode = val;
                }
            }
            FilterSlot::Number("from") => {
                if let Some(text) = &change.text_state {
                    self.year_from.clone_from(text);
                }
            }
            FilterSlot::Number(_) => {
                if let Some(text) = &change.text_state {
                    self.year_to.clone_from(text);
                }
            }
            FilterSlot::ChapterCount => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    self.chapter_count = idx;
                }
            }
        }
    }
}

pub(crate) fn collect_filter_params(
    filters: &[FilterChange],
    tags: Option<&[FilterTagDto]>,
) -> Vec<(String, String)> {
    let slots = filter_slots(tags);
    let state = FilterState::from_slots(&slots, filters);
    let mut params = Vec::new();
    let mut included = Vec::new();
    let mut excluded = Vec::new();

    for (pos, slot) in slots.iter().enumerate() {
        match slot {
            FilterSlot::Sort => {
                if state.sort.index != 0 || state.sort.ascending {
                    if let Some((_, value)) = usize::try_from(state.sort.index)
                        .ok()
                        .and_then(|idx| SORTS.get(idx))
                    {
                        params.push(("sort".to_owned(), (*value).to_owned()));
                    }
                    if state.sort.ascending {
                        params.push(("dir".to_owned(), "asc".to_owned()));
                    }
                }
            }
            FilterSlot::CheckBoxGroup { param, options } => {
                let selected: Vec<&str> = options
                    .iter()
                    .zip(state.checkbox_states.get(pos).into_iter().flatten())
                    .filter_map(|((_, val), &checked)| checked.then_some(*val))
                    .collect();
                if !selected.is_empty() {
                    params.push(((*param).to_owned(), selected.join(",")));
                }
            }
            FilterSlot::TagGroup(group) => {
                for (tag, &tri) in group
                    .iter()
                    .zip(state.tag_states.get(pos).into_iter().flatten())
                {
                    match tri {
                        TriState::Include => included.push(tag.id.as_str()),
                        TriState::Exclude => excluded.push(tag.id.as_str()),
                        TriState::Ignore => {}
                    }
                }
            }
            FilterSlot::TagMode => {
                if state.tag_mode == 1 {
                    params.push(("mode".to_owned(), "any".to_owned()));
                }
            }
            FilterSlot::Number("from") => {
                if let Ok(year) = state.year_from.trim().parse::<i32>() {
                    params.push(("from".to_owned(), year.to_string()));
                }
            }
            FilterSlot::Number(param) => {
                if let Ok(year) = state.year_to.trim().parse::<i32>() {
                    params.push(((*param).to_owned(), year.to_string()));
                }
            }
            FilterSlot::ChapterCount => {
                if let Some((_, Some(value))) = CHAPTER_COUNTS.get(state.chapter_count) {
                    params.push(("ch".to_owned(), (*value).to_owned()));
                }
            }
        }
    }

    if !included.is_empty() {
        params.push(("tags".to_owned(), included.join(",")));
    }
    if !excluded.is_empty() {
        params.push(("without".to_owned(), excluded.join(",")));
    }
    params
}
