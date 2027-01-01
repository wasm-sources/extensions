use ext_common::api::{Filter, FilterChange};

pub const UNLOADED_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";
const TYPE: &str = "Type";
const STATUS: &str = "Status";
const GENRES: &str = "Genres";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterData {
    pub types: Vec<(String, String)>,
    pub statuses: Vec<(String, String)>,
    pub genres: Vec<(String, String)>,
}

#[must_use]
pub fn unloaded() -> Vec<Filter> {
    vec![Filter::Header {
        name: UNLOADED_HINT.into(),
    }]
}

#[must_use]
pub fn loaded(data: &FilterData) -> Vec<Filter> {
    let mut filters = Vec::new();
    if !data.types.is_empty() {
        filters.push(select(TYPE, &data.types));
    }
    if !data.statuses.is_empty() {
        filters.push(select(STATUS, &data.statuses));
    }
    if !data.genres.is_empty() {
        filters.push(Filter::Group {
            name: GENRES.into(),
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

fn select(name: &str, options: &[(String, String)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: options.iter().map(|(label, _)| label.clone()).collect(),
        default: 0,
    }
}

#[must_use]
pub fn query_pairs(
    data: Option<&FilterData>,
    changes: &[FilterChange],
) -> Vec<(&'static str, String)> {
    let Some(data) = data else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    for (position, filter) in loaded(data).iter().enumerate() {
        let change = changes
            .iter()
            .find(|change| change.position == i32::try_from(position).unwrap_or(-1));
        match filter {
            Filter::Select { name, .. } if name == TYPE => {
                push_select(&mut pairs, "type", &data.types, change);
            }
            Filter::Select { name, .. } if name == STATUS => {
                push_select(&mut pairs, "status", &data.statuses, change);
            }
            Filter::Group { .. } => {
                for checked in checked_genres(changes, position, data) {
                    pairs.push(("genre[]", checked));
                }
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. } => {}
        }
    }
    pairs
}

fn push_select(
    pairs: &mut Vec<(&'static str, String)>,
    key: &'static str,
    options: &[(String, String)],
    change: Option<&FilterChange>,
) {
    let state = change.and_then(|change| change.select_state).unwrap_or(0);
    if let Some((_, value)) = usize::try_from(state)
        .ok()
        .and_then(|index| options.get(index))
    {
        pairs.push((key, value.clone()));
    }
}

fn checked_genres(changes: &[FilterChange], position: usize, data: &FilterData) -> Vec<String> {
    changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(position))
        .filter_map(|change| change.group_change.as_deref())
        .filter(|group| group.check_box_state == Some(true))
        .filter_map(|group| usize::try_from(group.position).ok())
        .filter_map(|index| data.genres.get(index))
        .map(|(_, value)| value.clone())
        .collect()
}
