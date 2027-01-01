use ext_common::api::{Filter, FilterChange};

pub(crate) const CATEGORY_POSITION: i32 = 1;
pub(crate) const TAG_POSITION: i32 = 2;
pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manhwa", "category/manhwa"),
    ("Manga", "category/manga"),
    ("Doujinshi", "category/doujinshi"),
    ("Artist CG", "category/artist-cg"),
    ("Porn Comics", "category/porn-comics"),
    ("Western", "category/western"),
    ("Non-H", "category/non-h"),
];

#[derive(Clone)]
pub(crate) struct Tag {
    pub name: String,
    pub slug: String,
}

pub(crate) fn build(tags: Option<&[Tag]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "Ignored when searching by text".to_owned(),
        },
        Filter::Select {
            name: "Category".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ];
    if let Some(tags) = tags {
        filters.push(Filter::Select {
            name: "Tag (overrides Category)".to_owned(),
            values: std::iter::once("Any".to_owned())
                .chain(tags.iter().map(|tag| tag.name.clone()))
                .collect(),
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

fn selected_state(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

pub(crate) fn selected_category(changes: &[FilterChange]) -> &'static str {
    selected_state(changes, CATEGORY_POSITION)
        .and_then(|state| CATEGORIES.get(state))
        .map_or("", |(_, path)| *path)
}

pub(crate) fn selected_tag(changes: &[FilterChange], tags: &[Tag]) -> Option<String> {
    let state = selected_state(changes, TAG_POSITION)?;
    tags.get(state.checked_sub(1)?).map(|tag| tag.slug.clone())
}
