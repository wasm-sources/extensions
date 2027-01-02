use ext_common::api::{Filter, FilterChange, SortSelection};

use crate::dto::TagDto;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const CATEGORIES: [(&str, &str); 4] = [
    ("日本漫画", "1"),
    ("韩国漫画", "2"),
    ("大陆漫画", "3"),
    ("港台漫画", "4"),
];

const STATUSES: [(&str, &str); 2] = [("连载中", "1"), ("已完结", "2")];

#[derive(Clone, Copy)]
enum Slot {
    Category,
    Tag,
    Status,
    Order,
}

pub(crate) fn build_filters(tags: Option<&[TagDto]>) -> Vec<Filter> {
    let mut filters = vec![select_filter(
        "分类",
        CATEGORIES.iter().map(|(name, _)| *name),
    )];
    if let Some(items) = tags {
        filters.push(select_filter(
            "标签",
            items.iter().map(|tag| tag.name.as_str()),
        ));
    }
    filters.push(select_filter(
        "进度",
        STATUSES.iter().map(|(name, _)| *name),
    ));
    filters.push(Filter::Sort {
        name: "排序".to_owned(),
        values: vec!["更新时间".to_owned()],
        default: Some(SortSelection {
            index: 0,
            ascending: false,
        }),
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

fn select_filter<'a>(name: &str, options: impl Iterator<Item = &'a str>) -> Filter {
    let mut values = vec!["全部".to_owned()];
    values.extend(options.map(str::to_owned));
    Filter::Select {
        name: name.to_owned(),
        values,
        default: 0,
    }
}

fn layout(tags: Option<&[TagDto]>) -> Vec<Slot> {
    let mut slots = vec![Slot::Category];
    if tags.is_some() {
        slots.push(Slot::Tag);
    }
    slots.extend([Slot::Status, Slot::Order]);
    slots
}

pub(crate) fn apply_filters(
    changes: &[FilterChange],
    tags: Option<&[TagDto]>,
    include_order: bool,
) -> Vec<(String, String)> {
    let slots = layout(tags);
    let mut category: Option<&str> = None;
    let mut tag_val: Option<String> = None;
    let mut status: Option<&str> = None;
    let mut ascending = false;
    for change in changes {
        let Ok(pos) = usize::try_from(change.position) else {
            continue;
        };
        let Some(&slot) = slots.get(pos) else {
            continue;
        };
        match slot {
            Slot::Category => {
                if let Some(idx) = change.select_state
                    && idx > 0
                    && let Ok(index) = usize::try_from(idx - 1)
                    && let Some(&(_, value)) = CATEGORIES.get(index)
                {
                    category = Some(value);
                }
            }
            Slot::Tag => {
                if let Some(items) = tags
                    && let Some(idx) = change.select_state
                    && idx > 0
                    && let Ok(index) = usize::try_from(idx - 1)
                    && let Some(item) = items.get(index)
                {
                    tag_val = Some(item.id.clone());
                }
            }
            Slot::Status => {
                if let Some(idx) = change.select_state
                    && idx > 0
                    && let Ok(index) = usize::try_from(idx - 1)
                    && let Some(&(_, value)) = STATUSES.get(index)
                {
                    status = Some(value);
                }
            }
            Slot::Order => {
                if let Some(selection) = &change.sort_state {
                    ascending = selection.ascending;
                }
            }
        }
    }
    let mut params = Vec::new();
    if let Some(value) = category {
        params.push(("category".to_owned(), value.to_owned()));
    }
    if let Some(value) = tag_val {
        params.push(("tag".to_owned(), value));
    }
    if let Some(value) = status {
        params.push(("status".to_owned(), value.to_owned()));
    }
    if include_order {
        params.push((
            "order".to_owned(),
            if ascending { "asc" } else { "desc" }.to_owned(),
        ));
    }
    params
}
