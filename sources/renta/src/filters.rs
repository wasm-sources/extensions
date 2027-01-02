use std::collections::{BTreeMap, HashMap, HashSet};

use ext_common::api::{Filter, FilterChange};

use crate::dto::{AGES, Aggregation, DEFAULT_FIELDS, SearchRequest};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
pub(crate) const FREE: &str = "free";
pub(crate) const BEST_SELLING: (&str, &str) = ("sales", "desc");
pub(crate) const NEWEST: (&str, &str) = ("latest_published_release", "desc");

pub(crate) const CATEGORIES: &str = "category_name";
pub(crate) const PUBLISHERS: &str = "brand_name";
pub(crate) const TAGS: &str = "tags";
pub(crate) const TAG_GROUPS: [(&str, &str); 3] = [
    ("tags_人物角色設定", "人物角色設定"),
    ("tags_職業屬性", "職業屬性"),
    ("tags_特殊", "特殊"),
];

const SORTS: [(&str, (&str, &str)); 5] = [
    ("綜合評價", ("_score", "desc")),
    ("更新時間：新→舊", NEWEST),
    ("更新時間：舊→新", ("latest_published_release", "asc")),
    ("銷量：高→低", BEST_SELLING),
    ("銷量：低→高", ("sales", "asc")),
];

const PRICES: [(&str, &str); 2] = [("免費", FREE), ("特價", "discount")];
const STATUSES: [&str; 2] = ["連載中", "已完結"];
const AGE_OPTIONS: [(&str, i32); 2] = [("普遍級", 0), ("限制級", 1)];

enum Slot {
    Sort,
    Price,
    Status,
    Age,
    Vertical,
    Category(Vec<String>),
    Publisher(Vec<String>),
    Tag(Vec<String>),
}

struct SearchState {
    sort_pair: (&'static str, &'static str),
    price_states: [bool; 2],
    status_states: [bool; 2],
    age_states: [bool; 2],
    vertical: bool,
    categories: Vec<String>,
    publisher: String,
    tags: Vec<String>,
}

impl SearchState {
    fn new(show_locked: bool) -> Self {
        Self {
            sort_pair: SORTS[0].1,
            price_states: [!show_locked, false],
            status_states: [false, false],
            age_states: [false, false],
            vertical: false,
            categories: Vec::new(),
            publisher: String::new(),
            tags: Vec::new(),
        }
    }

    fn apply_change(&mut self, slot: &Slot, change: &FilterChange) {
        match slot {
            Slot::Sort => {
                if let Some(idx) = change.select_state
                    && let Ok(index) = usize::try_from(idx)
                    && let Some(&(_, pair)) = SORTS.get(index)
                {
                    self.sort_pair = pair;
                }
            }
            Slot::Price => apply_pair_checkbox(&mut self.price_states, change),
            Slot::Status => apply_pair_checkbox(&mut self.status_states, change),
            Slot::Age => apply_pair_checkbox(&mut self.age_states, change),
            Slot::Vertical => {
                if let Some(val) = change.check_box_state {
                    self.vertical = val;
                }
            }
            Slot::Category(opts) => push_checked_option(&mut self.categories, opts, change),
            Slot::Publisher(opts) => {
                if let Some(idx) = change.select_state
                    && idx > 0
                    && let Ok(index) = usize::try_from(idx - 1)
                    && let Some(val) = opts.get(index)
                {
                    self.publisher.clone_from(val);
                }
            }
            Slot::Tag(opts) => push_checked_option(&mut self.tags, opts, change),
        }
    }

    fn into_request(self, page: i32, query: &str) -> SearchRequest {
        let prices: Vec<String> = PRICES
            .iter()
            .zip(self.price_states)
            .filter(|&(_, enabled)| enabled)
            .map(|((_, val), _)| (*val).to_owned())
            .collect();
        let statuses: Vec<String> = STATUSES
            .iter()
            .zip(self.status_states)
            .filter(|&(_, enabled)| enabled)
            .map(|(&val, _)| val.to_owned())
            .collect();
        let selected_ages: Vec<i32> = AGE_OPTIONS
            .iter()
            .zip(self.age_states)
            .filter(|&(_, enabled)| enabled)
            .map(|(&(_, val), _)| val)
            .collect();
        let adult = if selected_ages.is_empty() {
            AGES.to_vec()
        } else {
            selected_ages
        };
        let mut sort_map = BTreeMap::new();
        sort_map.insert(self.sort_pair.0, self.sort_pair.1);
        SearchRequest {
            page: page - 1,
            sort: vec![sort_map],
            prices,
            query: query.to_owned(),
            statuses,
            categories: self.categories,
            publisher: self.publisher,
            tags: self.tags,
            name: if self.vertical {
                "直條式漫畫".to_owned()
            } else {
                String::new()
            },
            adult,
            group: "漫畫",
            fields: DEFAULT_FIELDS.to_vec(),
        }
    }
}

fn apply_pair_checkbox(states: &mut [bool; 2], change: &FilterChange) {
    if let Some(child) = change.group_change.as_deref()
        && let Ok(idx) = usize::try_from(child.position)
        && let Some(val) = child.check_box_state
        && let Some(slot_ref) = states.get_mut(idx)
    {
        *slot_ref = val;
    }
}

fn push_checked_option(target: &mut Vec<String>, opts: &[String], change: &FilterChange) {
    if let Some(child) = change.group_change.as_deref()
        && child.check_box_state == Some(true)
        && let Ok(idx) = usize::try_from(child.position)
        && let Some(val) = opts.get(idx)
    {
        target.push(val.clone());
    }
}

fn collect_options(aggregations: Option<&[Aggregation]>) -> HashMap<&str, Vec<String>> {
    aggregations
        .unwrap_or(&[])
        .iter()
        .map(|agg| (agg.field.as_str(), agg.options()))
        .collect()
}

pub(crate) fn build_filters(
    aggregations: Option<&[Aggregation]>,
    show_locked: bool,
) -> Vec<Filter> {
    let options = collect_options(aggregations);
    let mut filters = vec![
        Filter::Select {
            name: "排序".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Group {
            name: "價格".to_owned(),
            filters: vec![
                Filter::CheckBox {
                    name: "免費".to_owned(),
                    default: !show_locked,
                },
                Filter::CheckBox {
                    name: "特價".to_owned(),
                    default: false,
                },
            ],
        },
        checkbox_group("狀態", STATUSES.iter().copied()),
        checkbox_group("年齡", AGE_OPTIONS.iter().map(|(label, _)| *label)),
        Filter::CheckBox {
            name: "只看直條式漫畫".to_owned(),
            default: false,
        },
    ];
    if let Some(cats) = options.get(CATEGORIES) {
        filters.push(checkbox_group("分類", cats.iter().map(String::as_str)));
    }
    if let Some(pubs) = options.get(PUBLISHERS) {
        let mut values = vec!["全部".to_owned()];
        values.extend(pubs.iter().cloned());
        filters.push(Filter::Select {
            name: "出版社".to_owned(),
            values,
            default: 0,
        });
    }
    if let Some(all_tags) = options.get(TAGS) {
        let grouped: HashSet<&str> = TAG_GROUPS
            .iter()
            .filter_map(|(field, _)| options.get(field))
            .flat_map(|list| list.iter().map(String::as_str))
            .collect();
        let other: Vec<&str> = all_tags
            .iter()
            .map(String::as_str)
            .filter(|tag| !grouped.contains(*tag))
            .collect();
        filters.push(checkbox_group("標籤", other.into_iter()));
    }
    for (field, name) in TAG_GROUPS {
        if let Some(group_tags) = options.get(field) {
            filters.push(checkbox_group(name, group_tags.iter().map(String::as_str)));
        }
    }
    if aggregations.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

fn checkbox_group<'a>(name: &str, labels: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .map(|label| Filter::CheckBox {
                name: label.to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn slot_layout(aggregations: Option<&[Aggregation]>) -> Vec<Slot> {
    let options = collect_options(aggregations);
    let mut slots = vec![
        Slot::Sort,
        Slot::Price,
        Slot::Status,
        Slot::Age,
        Slot::Vertical,
    ];
    if let Some(cats) = options.get(CATEGORIES) {
        slots.push(Slot::Category(cats.clone()));
    }
    if let Some(pubs) = options.get(PUBLISHERS) {
        slots.push(Slot::Publisher(pubs.clone()));
    }
    if let Some(all_tags) = options.get(TAGS) {
        let grouped: HashSet<&str> = TAG_GROUPS
            .iter()
            .filter_map(|(field, _)| options.get(field))
            .flat_map(|list| list.iter().map(String::as_str))
            .collect();
        let other: Vec<String> = all_tags
            .iter()
            .filter(|tag| !grouped.contains(tag.as_str()))
            .cloned()
            .collect();
        slots.push(Slot::Tag(other));
    }
    for (field, _) in TAG_GROUPS {
        if let Some(group_tags) = options.get(field) {
            slots.push(Slot::Tag(group_tags.clone()));
        }
    }
    slots
}

pub(crate) fn build_search_request(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    aggregations: Option<&[Aggregation]>,
    show_locked: bool,
) -> SearchRequest {
    let slots = slot_layout(aggregations);
    let mut state = SearchState::new(show_locked);
    for change in changes {
        if let Ok(pos) = usize::try_from(change.position)
            && let Some(slot) = slots.get(pos)
        {
            state.apply_change(slot, change);
        }
    }
    state.into_request(page, query)
}
