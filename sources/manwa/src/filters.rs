use std::fmt::Write as _;

use ext_common::api::{Filter, FilterChange, SourceError};
use scraper::Html;
use url::Url;

use crate::parse::{select, text};

type Select = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const SELECTS: [Select; 4] = [
    (
        "状态",
        "end",
        &[("全部", ""), ("连载中", "2"), ("完结", "1")],
    ),
    (
        "类型",
        "gender",
        &[
            ("全部", "-1"),
            ("一般向", "2"),
            ("BL向", "0"),
            ("禁漫", "1"),
            ("TL向", "3"),
            ("GL向", "4"),
        ],
    ),
    (
        "地区",
        "area",
        &[
            ("全部", ""),
            ("韩国", "2"),
            ("日漫", "3"),
            ("国漫", "4"),
            ("台漫", "5"),
            ("其他", "6"),
            ("未分类", "1"),
        ],
    ),
    (
        "排序",
        "sort",
        &[("最新", "-1"), ("最旧", "0"), ("收藏", "1"), ("新漫", "2")],
    ),
];

pub(crate) fn tags(document: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let mut tags: Vec<(String, String)> = Vec::new();
    for tag in document.select(&select("div.manga-filter-row.tags > a")?) {
        let name = text(tag);
        let value = tag.attr("data-val").unwrap_or_default().to_owned();
        if let Some(existing) = tags.iter_mut().find(|(label, _)| *label == name) {
            existing.1 = value;
        } else {
            tags.push((name, value));
        }
    }
    if tags.is_empty() {
        tags.push(("全部".to_owned(), String::new()));
    }
    Ok(tags)
}

pub(crate) fn filters(tags: Option<&[(String, String)]>) -> Vec<Filter> {
    let mut result: Vec<_> = SELECTS
        .iter()
        .map(|(name, _, options)| Filter::Select {
            name: (*name).to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        })
        .collect();
    if let Some(tags) = tags {
        result.push(Filter::Group {
            name: "标签".to_owned(),
            filters: tags
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: name.clone(),
                    default: false,
                })
                .collect(),
        });
    } else {
        result.push(Filter::Separator {
            name: String::new(),
        });
        result.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
    }
    result
}

pub(crate) fn search_url(
    base: &str,
    page: i32,
    query: &str,
    changes: &[FilterChange],
    tags: Option<&[(String, String)]>,
) -> Result<Url, SourceError> {
    let mut url = Url::parse(base).map_err(crate::other)?;
    let mut pairs = Vec::new();
    if query.is_empty() || query.contains('-') {
        url.set_path("/booklist");
        for (position, (_, key, options)) in (0..).zip(SELECTS) {
            let state = changes
                .iter()
                .rev()
                .find(|change| change.position == position && change.select_state.is_some())
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .unwrap_or_default();
            let (_, value) = options
                .get(state)
                .ok_or_else(|| crate::other("invalid select state"))?;
            pairs.push(format!("{key}={value}"));
        }
        if let Some(tags) = tags {
            let selected = |position| {
                changes
                    .iter()
                    .rev()
                    .filter(|change| change.position == 4)
                    .filter_map(|change| change.group_change.as_deref())
                    .find(|change| usize::try_from(change.position) == Ok(position))
                    .and_then(|change| change.check_box_state)
                    == Some(true)
            };
            if selected(0) {
                pairs.push("tag".to_owned());
            } else {
                let value = tags
                    .iter()
                    .enumerate()
                    .filter(|(position, _)| selected(*position))
                    .map(|(_, (_, value))| value.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                pairs.push(format!("tag={}", encode_parameter(&value)));
            }
        }
    } else {
        url.set_path("/search");
        pairs.push(format!("keyword={}", encode_parameter(query)));
    }
    if page > 1 {
        pairs.push(format!("page={page}"));
    }
    url.set_query(Some(&pairs.join("&")));
    Ok(url)
}

fn encode_parameter(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if (0x21..0x7f).contains(&byte) && !b"!\"#$%&'()+,/:;<=>?@[]\\^`{|}~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _formatted = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_uses_okhttp_parameter_encoding() {
        let url = search_url("https://example.com", 2, "a + b?*~", &[], None).unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.com/search?keyword=a%20%2B%20b%3F*%7E&page=2"
        );
    }
}
