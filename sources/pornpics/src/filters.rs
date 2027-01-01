use ext_common::api::{Filter, FilterChange};

use crate::dto::Category;
use crate::i18n::text;

const FIRST_GROUP: usize = 8;
const ACTIVE_TYPE: usize = 5;
const UNLOADED_HEADER: &str = "Tap 'Reset' to load filters";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Category,
    Tag,
    PornStar,
    Channel,
}

const KINDS: [Kind; 4] = [Kind::Category, Kind::Tag, Kind::PornStar, Kind::Channel];

impl Kind {
    fn active_key(self) -> &'static str {
        match self {
            Self::Category => "filter.active-category-type.option.categories",
            Self::Tag => "filter.active-category-type.option.tags",
            Self::PornStar => "filter.active-category-type.option.porn-star",
            Self::Channel => "filter.active-category-type.option.channels",
        }
    }

    fn title_key(self) -> &'static str {
        match self {
            Self::Category => "filter.category-type.categories.title",
            Self::Tag => "filter.category-type.tags.title",
            Self::PornStar => "filter.category-type.porn-star.title",
            Self::Channel => "filter.category-type.channels.title",
        }
    }
}

#[derive(Default)]
pub(crate) struct FilterData {
    pub categories: Vec<Category>,
    pub tags: Vec<Category>,
    pub pornstars: Vec<Category>,
    pub channels: Vec<Category>,
}

pub(crate) struct Choice {
    pub kind: Kind,
    pub name: String,
    pub link: String,
}

impl FilterData {
    fn groups(&self) -> Vec<(Kind, Vec<Category>)> {
        [
            (Kind::Category, &self.categories),
            (Kind::Tag, &self.tags),
            (Kind::PornStar, &self.pornstars),
            (Kind::Channel, &self.channels),
        ]
        .into_iter()
        .filter(|(_, options)| !options.is_empty())
        .map(|(kind, options)| {
            let mut sorted = options.clone();
            sorted.sort_by(|a, b| a.name.cmp(&b.name));
            (kind, sorted)
        })
        .collect()
    }
}

pub(crate) fn state(changes: &[FilterChange], position: usize) -> usize {
    changes
        .iter()
        .rev()
        .filter(|change| usize::try_from(change.position) == Ok(position))
        .find_map(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_default()
}

pub(crate) fn list(zh: bool, data: Option<&FilterData>) -> Vec<Filter> {
    let label = |key: &str| text(zh, key).to_owned();
    let separator = || Filter::Separator {
        name: String::new(),
    };
    let mut filters = vec![
        Filter::Select {
            name: label("filter.time.title"),
            values: vec![
                label("filter.time.option.popular"),
                label("filter.time.option.recent"),
            ],
            default: 0,
        },
        separator(),
        Filter::Header {
            name: label("filter.header.ignored-when-search"),
        },
        separator(),
        Filter::Header {
            name: label("filter.header.select-active-category-type"),
        },
        Filter::Select {
            name: label("filter.active-category-type.title"),
            values: KINDS.iter().map(|kind| label(kind.active_key())).collect(),
            default: 0,
        },
        separator(),
        Filter::Header {
            name: label("filter.header.select-category-type-param"),
        },
    ];
    if let Some(data) = data {
        filters.extend(
            data.groups()
                .into_iter()
                .map(|(kind, options)| Filter::Select {
                    name: label(kind.title_key()),
                    values: options.into_iter().map(|option| option.name).collect(),
                    default: 0,
                }),
        );
    } else {
        filters.extend([
            separator(),
            Filter::Header {
                name: UNLOADED_HEADER.into(),
            },
        ]);
    }
    filters
}

pub(crate) fn selected(data: &FilterData, changes: &[FilterChange]) -> Option<Choice> {
    let kind = *KINDS.get(state(changes, ACTIVE_TYPE))?;
    let (index, (_, options)) = data
        .groups()
        .into_iter()
        .enumerate()
        .find(|(_, (group, _))| *group == kind)?;
    let option = options.get(state(changes, FIRST_GROUP + index))?;
    Some(Choice {
        kind,
        name: option.name.clone(),
        link: option.link.clone(),
    })
}
