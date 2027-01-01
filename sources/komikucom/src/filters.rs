use ext_common::api::{Filter, FilterChange};
use serde::Deserialize;

pub(crate) const SORT_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;
pub(crate) const TYPE_POSITION: i32 = 2;
pub(crate) const GENRE_POSITION: i32 = 3;

type Choice = (String, String);

#[derive(Deserialize)]
pub(crate) struct FilterResponse {
    genres: Option<Vec<String>>,
    statuses: Option<Vec<String>>,
    types: Option<Vec<String>>,
    sorts: Option<Vec<SortDto>>,
}

#[derive(Deserialize)]
pub(crate) struct SortDto {
    key: Option<String>,
    label: Option<String>,
}

#[derive(Clone)]
pub(crate) struct FilterData {
    sorts: Vec<Choice>,
    statuses: Vec<Choice>,
    types: Vec<Choice>,
    genres: Vec<String>,
}

impl FilterData {
    #[must_use]
    pub(crate) fn from_response(response: FilterResponse) -> Self {
        let sorts = response
            .sorts
            .unwrap_or_default()
            .into_iter()
            .map(|sort| {
                let key = sort.key.unwrap_or_default();
                let label = sort.label.unwrap_or_else(|| key.clone());
                (label, key)
            })
            .collect();
        let statuses = response
            .statuses
            .unwrap_or_default()
            .into_iter()
            .filter(|status| status != "ngoing")
            .map(uri_pair)
            .collect();
        let types = response
            .types
            .unwrap_or_default()
            .into_iter()
            .map(uri_pair)
            .collect();
        Self {
            sorts,
            statuses,
            types,
            genres: response.genres.unwrap_or_default(),
        }
    }

    #[must_use]
    pub(crate) fn filters(&self) -> Vec<Filter> {
        let mut filters = vec![
            select_filter("Sort", &self.sorts, "update"),
            select_filter("Status", &self.statuses, ""),
            select_filter("Type", &self.types, ""),
        ];
        filters.extend(self.genres.iter().map(|genre| Filter::CheckBox {
            name: genre.clone(),
            default: false,
        }));
        filters
    }

    #[must_use]
    pub(crate) fn query(&self, changes: &[FilterChange]) -> Vec<(&'static str, String)> {
        let mut pairs = Vec::new();
        if let Some(sort) = select_value(&self.sorts, "update", changes, SORT_POSITION) {
            pairs.push(("sort", sort));
        }
        if let Some(status) = select_value(&self.statuses, "", changes, STATUS_POSITION) {
            pairs.push(("status", status));
        }
        if let Some(kind) = select_value(&self.types, "", changes, TYPE_POSITION) {
            pairs.push(("type", kind));
        }
        for (index, genre) in self.genres.iter().enumerate() {
            let position = GENRE_POSITION + i32::try_from(index).unwrap_or(i32::MAX);
            if is_checked(changes, position) {
                pairs.push(("genres", genre.clone()));
            }
        }
        pairs
    }
}

fn uri_pair(value: String) -> Choice {
    if value == "Semua" {
        ("Semua".to_owned(), String::new())
    } else {
        (value.clone(), value)
    }
}

fn default_index(options: &[Choice], default: &str) -> usize {
    options
        .iter()
        .position(|(_, value)| value == default)
        .unwrap_or(0)
}

fn select_filter(name: &str, options: &[Choice], default: &str) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|(label, _)| label.clone()).collect(),
        default: i32::try_from(default_index(options, default)).unwrap_or(0),
    }
}

fn select_value(
    options: &[Choice],
    default: &str,
    changes: &[FilterChange],
    position: i32,
) -> Option<String> {
    let state = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_else(|| default_index(options, default));
    options
        .get(state)
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty())
}

fn is_checked(changes: &[FilterChange], position: i32) -> bool {
    changes
        .iter()
        .any(|change| change.position == position && change.check_box_state == Some(true))
}
