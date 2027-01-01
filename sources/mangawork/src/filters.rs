use std::fmt::Write;

use ext_common::api::{Filter, FilterChange};

use crate::sites::{Choice, Site};

const SEARCH_ORDER_DEFAULT: &str = "title";

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct Query {
    pub order: String,
    pub status: String,
    pub kind: String,
    pub extras: Vec<(&'static str, String)>,
}

fn default_index(options: &[Choice], value: &str) -> i32 {
    options
        .iter()
        .position(|choice| choice.value == value)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(0)
}

pub(crate) fn filters(site: &Site) -> Vec<Filter> {
    let mut filters = Vec::new();
    if !site.order_options.is_empty() {
        filters.push(select(
            "Sort by",
            &site.order_options,
            default_index(&site.order_options, SEARCH_ORDER_DEFAULT),
        ));
    }
    if !site.status_options.is_empty() {
        filters.push(select("Status", &site.status_options, 0));
    }
    if !site.type_options.is_empty() {
        filters.push(select("Type", &site.type_options, 0));
    }
    if !site.genre_options.is_empty() {
        filters.push(group("Genre", &site.genre_options));
    }
    if !site.year_options.is_empty() {
        filters.push(group("Years", &site.year_options));
    }
    filters
}

fn select(name: &str, options: &[Choice], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|choice| choice.label.clone()).collect(),
        default,
    }
}

fn group(name: &str, options: &[Choice]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|choice| Filter::CheckBox {
                name: choice.label.clone(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) struct Positions {
    order: Option<i32>,
    status: Option<i32>,
    kind: Option<i32>,
    genre: Option<i32>,
    year: Option<i32>,
}

impl Positions {
    pub(crate) fn for_site(site: &Site) -> Self {
        let mut next = 0;
        let mut take = |present: bool| {
            present.then(|| {
                next += 1;
                next - 1
            })
        };
        Self {
            order: take(!site.order_options.is_empty()),
            status: take(!site.status_options.is_empty()),
            kind: take(!site.type_options.is_empty()),
            genre: take(!site.genre_options.is_empty()),
            year: take(!site.year_options.is_empty()),
        }
    }
}

pub(crate) fn query(site: &Site, changes: &[FilterChange], default_order: &str) -> Query {
    let positions = Positions::for_site(site);
    let order = positions
        .order
        .and_then(|position| selected(changes, position, &site.order_options))
        .unwrap_or_else(|| default_order.to_owned());
    let status = positions
        .status
        .and_then(|position| selected(changes, position, &site.status_options))
        .unwrap_or_default();
    let kind = positions
        .kind
        .and_then(|position| selected(changes, position, &site.type_options))
        .unwrap_or_default();
    let mut extras = Vec::new();
    if let Some(position) = positions.genre {
        extras.extend(checked(changes, position, &site.genre_options, "genre[]"));
    }
    if let Some(position) = positions.year {
        extras.extend(checked(changes, position, &site.year_options, "years[]"));
    }
    Query {
        order,
        status,
        kind,
        extras,
    }
}

fn selected(changes: &[FilterChange], position: i32, options: &[Choice]) -> Option<String> {
    let change = changes.iter().find(|change| change.position == position)?;
    let index = change
        .select_state
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options.get(index).map(|choice| choice.value.clone())
}

fn checked(
    changes: &[FilterChange],
    position: i32,
    options: &[Choice],
    param: &'static str,
) -> Vec<(&'static str, String)> {
    let mut states = vec![false; options.len()];
    for child in changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
    {
        let index = usize::try_from(child.position).ok();
        if let (Some(index), Some(value)) = (index, child.check_box_state)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = value;
        }
    }
    options
        .iter()
        .zip(states)
        .filter(|(_, checked)| *checked)
        .map(|(choice, _)| (param, choice.value.clone()))
        .collect()
}

pub(crate) fn multipart(parts: &[(&str, String)]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----mangaworkFormBoundary4Qx7VtRo2Lp9";
    let mut body = String::new();
    for (name, value) in parts {
        let _formatted = write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _formatted = write!(body, "--{BOUNDARY}--\r\n");
    (
        format!("multipart/form-data; boundary={BOUNDARY}"),
        body.into_bytes(),
    )
}
