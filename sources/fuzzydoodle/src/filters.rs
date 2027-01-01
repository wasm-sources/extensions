use ext_common::api::{Filter, FilterChange, SourceError};
use scraper::{ElementRef, Html};

use crate::html::{own_text, parse_selector};

pub(crate) type Options = Vec<(String, String)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilterData {
    pub types: Options,
    pub statuses: Options,
    pub genres: Options,
}

pub(crate) fn parse_filter_data(doc: &Html) -> Result<FilterData, SourceError> {
    let grid_sel = parse_selector("div.grid > div.flex")?;
    let mut genres = Vec::new();
    for block in doc.select(&grid_sel) {
        if !has_genre_input(block) {
            continue;
        }
        let label_sel = parse_selector("label")?;
        let input_sel = parse_selector("input")?;
        let Some(label) = block.select(&label_sel).next().map(own_text) else {
            continue;
        };
        let Some(input) = block.select(&input_sel).next() else {
            continue;
        };
        genres.push((label, input.attr("value").unwrap_or_default().to_owned()));
    }
    Ok(FilterData {
        types: options(doc, "select[name=type] > option")?,
        statuses: options(doc, "select[name=status] > option")?,
        genres,
    })
}

fn has_genre_input(block: ElementRef<'_>) -> bool {
    block.children().filter_map(ElementRef::wrap).any(|child| {
        child.value().name() == "input" && child.value().attr("name") == Some("genre[]")
    })
}

fn options(doc: &Html, css: &str) -> Result<Options, SourceError> {
    let sel = parse_selector(css)?;
    Ok(doc
        .select(&sel)
        .map(|option| {
            (
                own_text(option),
                option.attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

pub(crate) fn filters(data: &FilterData) -> Vec<Filter> {
    let mut filters = Vec::new();
    if !data.types.is_empty() {
        filters.push(select("Type", &data.types));
    }
    if !data.statuses.is_empty() {
        filters.push(select("Status", &data.statuses));
    }
    if !data.genres.is_empty() {
        filters.push(Filter::Group {
            name: "Genres".to_owned(),
            filters: data
                .genres
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: label.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    filters
}

fn select(name: &str, options: &Options) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|(label, _)| label.clone()).collect(),
        default: 0,
    }
}

pub(crate) fn url_params(
    data: &FilterData,
    changes: &[FilterChange],
) -> Vec<(&'static str, String)> {
    let mut params = Vec::new();
    let mut position = 0;
    for (key, options, present) in [
        ("type", &data.types, !data.types.is_empty()),
        ("status", &data.statuses, !data.statuses.is_empty()),
    ] {
        if !present {
            continue;
        }
        let state = select_state(changes, position);
        if let Some((_, value)) = options.get(state) {
            params.push((key, value.clone()));
        }
        position += 1;
    }
    if !data.genres.is_empty() {
        let checked = checked_states(changes, position, data.genres.len());
        for (index, value) in checked.into_iter().enumerate() {
            if let (true, Some((_, slug))) = (value, data.genres.get(index)) {
                params.push(("genre[]", slug.clone()));
            }
        }
    }
    params
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn checked_states(changes: &[FilterChange], position: i32, len: usize) -> Vec<bool> {
    let mut states = vec![false; len];
    let children = changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref());
    for child in children {
        let index = usize::try_from(child.position).ok();
        if let (Some(index), Some(value)) = (index, child.check_box_state)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = value;
        }
    }
    states
}
