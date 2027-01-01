use ext_common::api::{Filter, FilterChange, SourceError};
use serde::Serialize;

const ORDER: [(&str, &str); 3] = [
    ("Any Order", "0"),
    ("Popular", "popular"),
    ("Newest", "newest"),
];
const QUALITY: [(&str, &str); 2] = [("All Quality", "0"), ("HD", "hd")];
const ORDER_POSITION: i32 = 2;
const QUALITY_POSITION: i32 = 3;
const TAG_POSITION: i32 = 4;
const CACHE_AGE_MS: i64 = 3 * 24 * 60 * 60 * 1_000;

#[derive(Clone)]
pub(crate) struct Tag {
    pub name: String,
    pub value: String,
}

#[derive(Default)]
pub(crate) struct FilterCache {
    pub tags: Option<Vec<Tag>>,
    fetched_at: i64,
    failed_attempts: u8,
}

impl FilterCache {
    pub(crate) fn needs_refresh(&self, now: i64) -> bool {
        self.failed_attempts < 3
            && (self.tags.is_none() || now.saturating_sub(self.fetched_at) > CACHE_AGE_MS)
    }

    pub(crate) fn record(&mut self, result: Result<Vec<Tag>, SourceError>, now: i64) {
        match result {
            Ok(tags) => {
                self.tags = Some(tags);
                self.fetched_at = now;
                self.failed_attempts = 0;
            }
            Err(_) => self.failed_attempts += 1,
        }
    }
}

pub(crate) fn build_filters(tags: Option<&[Tag]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "Filters ignored with text search".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        select("Order", &ORDER),
        select("Quality", &QUALITY),
    ];
    match tags {
        Some([]) => {}
        Some(tags) => filters.push(Filter::Group {
            name: "Tags".to_owned(),
            filters: tags
                .iter()
                .map(|tag| Filter::CheckBox {
                    name: tag.name.clone(),
                    default: false,
                })
                .collect(),
        }),
        None => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ]),
    }
    filters
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[derive(Serialize)]
struct GridFilter<'a> {
    content: &'a str,
    quality: &'a str,
    label: &'a str,
    ord: &'a str,
}

pub(crate) fn tag_changes(filters: &[FilterChange]) -> impl Iterator<Item = &FilterChange> {
    filters
        .iter()
        .filter(|change| change.position == TAG_POSITION)
        .filter_map(|change| change.group_change.as_deref())
}

pub(crate) fn grid_content(filters: &[FilterChange], tags: &[Tag]) -> Result<String, SourceError> {
    let mut checked = vec![false; tags.len()];
    for change in tag_changes(filters) {
        if let Some(state) = change.check_box_state
            && let Ok(index) = usize::try_from(change.position)
            && let Some(checked) = checked.get_mut(index)
        {
            *checked = state;
        }
    }
    let label = tags
        .iter()
        .zip(checked)
        .filter(|(_, selected)| *selected)
        .map(|(tag, _)| tag.value.as_str())
        .collect::<Vec<_>>()
        .join("+");
    serde_json::to_string(&GridFilter {
        content: "pix",
        quality: selected(filters, QUALITY_POSITION, &QUALITY)?,
        label: if label.is_empty() { "0" } else { &label },
        ord: selected(filters, ORDER_POSITION, &ORDER)?,
    })
    .map_err(|error| SourceError::Other(error.to_string()))
}

fn selected<'a>(
    filters: &[FilterChange],
    position: i32,
    options: &[(&str, &'a str)],
) -> Result<&'a str, SourceError> {
    let value = filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.select_state)
        .next_back()
        .unwrap_or_default();
    usize::try_from(value)
        .ok()
        .and_then(|index| options.get(index))
        .map(|(_, value)| *value)
        .ok_or_else(|| SourceError::Other(format!("invalid select state {value} at {position}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_content_keeps_panel_order_and_joins_tags() {
        let tags = ["first", "second"].map(|value| Tag {
            name: value.to_owned(),
            value: value.to_owned(),
        });
        let filters = serde_json::from_str::<Vec<FilterChange>>(
            r#"[
            {"position":2,"selectState":2},
            {"position":3,"selectState":1},
            {"position":4,"groupChange":{"position":1,"checkBoxState":true}},
            {"position":4,"groupChange":{"position":0,"checkBoxState":true}}
        ]"#,
        )
        .unwrap();
        assert_eq!(
            grid_content(&filters, &tags).unwrap(),
            r#"{"content":"pix","quality":"hd","label":"first+second","ord":"newest"}"#
        );
    }
}
