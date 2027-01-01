use ext_common::api::{Filter, FilterChange};

const SORT_NAMES: [&str; 6] = [
    "按发布排序",
    "按发布排序(逆序)",
    "按更新排序",
    "按更新排序(逆序)",
    "按点击排序",
    "按点击排序(逆序)",
];
const SORT_KEYS: [&str; 6] = [
    "post/", "-post/", "update/", "-update/", "click/", "-click/",
];
const CATEGORY_HEADER: &str = "分类筛选（搜索文本时无效）";
const UNLOADED_HINT: &str = "Tap 'Reset' to load filters";

#[derive(Clone, Debug)]
pub(crate) struct Category {
    pub name: String,
    pub values: Vec<String>,
    pub uri_parts: Vec<String>,
}

pub(crate) fn unloaded() -> Vec<Filter> {
    vec![
        sort_filter(),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: UNLOADED_HINT.into(),
        },
    ]
}

pub(crate) fn loaded(categories: &[Category]) -> Vec<Filter> {
    let mut filters = vec![Filter::Header {
        name: CATEGORY_HEADER.into(),
    }];
    filters.extend(categories.iter().map(|category| Filter::Select {
        name: category.name.clone(),
        values: category.values.clone(),
        default: 0,
    }));
    filters.push(sort_filter());
    filters
}

fn sort_filter() -> Filter {
    Filter::Select {
        name: "排序方式".into(),
        values: SORT_NAMES.iter().map(|name| (*name).to_owned()).collect(),
        default: 0,
    }
}

pub(crate) fn list_path(categories: &[Category], changes: &[FilterChange], page: i32) -> String {
    let parts: Vec<String> = categories
        .iter()
        .enumerate()
        .filter_map(|(index, category)| {
            category
                .uri_parts
                .get(state_at(changes, index + 1))
                .filter(|part| !part.is_empty())
                .cloned()
        })
        .collect();
    let sort_position = if categories.is_empty() {
        0
    } else {
        categories.len() + 1
    };
    let sort = SORT_KEYS
        .get(state_at(changes, sort_position))
        .copied()
        .unwrap_or("post/");
    format!("/list/{}-/{sort}?page={page}", parts.join("-"))
}

fn state_at(changes: &[FilterChange], position: usize) -> usize {
    changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}
