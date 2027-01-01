use std::fmt::Write;

use ext_common::api::{Filter, FilterChange};

use crate::sites::Site;

const STATUS: &[(&str, &str)] = &[
    ("@all", ""),
    ("@status_ongoing", "Ongoing"),
    ("@status_completed", "Completed"),
    ("@status_dropped", "Dropped"),
    ("@status_upcoming", "Upcoming"),
    ("@status_hiatus", "Hiatus"),
    ("@status_cancelled", "Cancelled"),
];
const TYPES: &[(&str, &str)] = &[
    ("@all", ""),
    ("@type_manga", "Manga"),
    ("@type_manhua", "Manhua"),
    ("@type_manhwa", "Manhwa"),
    ("@type_novel", "Novel"),
    ("@type_web_novel_jp", "Web Novel (JP)"),
    ("@type_web_novel_kr", "Web Novel (KR)"),
    ("@type_web_novel_cn", "Web Novel (CN)"),
    ("@type_doujinshi", "Doujinshi"),
];
const LANGUAGES: &[(&str, &str)] = &[
    ("@all", ""),
    ("Indonesian", "Indonesian"),
    ("English", "English"),
];

pub(crate) fn message(lang: &str, key: &str) -> &'static str {
    let english = include_str!("../i18n/messages_en.properties");
    let messages = match lang {
        "ar" => include_str!("../i18n/messages_ar.properties"),
        "es" => include_str!("../i18n/messages_es.properties"),
        "id" => include_str!("../i18n/messages_id.properties"),
        "pt-BR" => include_str!("../i18n/messages_pt_br.properties"),
        _ => english,
    };
    [messages, english]
        .into_iter()
        .find_map(|resource| {
            resource
                .lines()
                .filter_map(|line| line.split_once('='))
                .find_map(|(name, value)| (name == key).then_some(value))
        })
        .unwrap_or_default()
}

fn select_options<'a>(
    custom: Option<&'a [[String; 2]]>,
    default: &'static [(&'static str, &'static str)],
) -> Vec<(&'a str, &'a str)> {
    custom.map_or_else(
        || default.to_vec(),
        |items| {
            items
                .iter()
                .map(|[name, value]| (name.as_str(), value.as_str()))
                .collect()
        },
    )
}

fn selects(site: &Site) -> impl Iterator<Item = (&'static str, Vec<(&str, &str)>)> {
    [
        (
            site.has_status_filter,
            "status_filter_title",
            select_options(site.status_options.as_deref(), STATUS),
        ),
        (
            site.has_type_filter,
            "type_filter_title",
            select_options(site.type_options.as_deref(), TYPES),
        ),
        (
            site.has_language_filter,
            "language_filter_title",
            LANGUAGES.to_vec(),
        ),
    ]
    .into_iter()
    .filter_map(|(enabled, title, options)| enabled.then_some((title, options)))
}

fn genre_entries(site: &Site) -> Vec<(&str, &str)> {
    site.genre_options.as_ref().map_or_else(
        || {
            site.genres
                .iter()
                .map(|name| (name.as_str(), name.as_str()))
                .collect()
        },
        |items| {
            items
                .iter()
                .map(|[name, value]| (name.as_str(), value.as_str()))
                .collect()
        },
    )
}

pub(crate) fn filters(site: &Site) -> Vec<Filter> {
    if !site.has_filters {
        return Vec::new();
    }
    let mut filters = vec![
        Filter::Header {
            name: message(&site.lang, "filter_warning").to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
    ];
    filters.extend(selects(site).map(|(key, options)| {
        Filter::Select {
            name: message(&site.lang, key).to_owned(),
            values: options
                .into_iter()
                .map(|(name, _)| {
                    name.strip_prefix('@')
                        .map_or(name, |key| message(&site.lang, key))
                        .to_owned()
                })
                .collect(),
            default: 0,
        }
    }));
    if site.has_genre_filter {
        filters.push(Filter::Group {
            name: message(&site.lang, "genre_filter_title").to_owned(),
            filters: genre_entries(site)
                .into_iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: name.to_owned(),
                    default: false,
                })
                .collect(),
        });
    }
    filters
}

fn label(value: &str) -> String {
    format!("label:\"{}\"", value.trim())
}

fn add_filters(query: &mut String, site: &Site, filters: &[FilterChange]) {
    let mut position = 2;
    for (_, options) in selects(site) {
        if let Some((_, value)) = filters
            .iter()
            .filter(|state| state.position == position)
            .filter_map(|state| state.select_state.and_then(|idx| usize::try_from(idx).ok()))
            .next_back()
            .and_then(|idx| options.get(idx))
            .filter(|(_, value)| !value.trim().is_empty())
        {
            query.push_str(&label(value));
            query.push(' ');
        }
        position += 1;
    }
    if site.has_genre_filter {
        let genres = genre_entries(site);
        let mut checked = vec![false; genres.len()];
        for change in filters
            .iter()
            .filter(|state| state.position == position)
            .filter_map(|state| state.group_change.as_deref())
        {
            if let Ok(index) = usize::try_from(change.position)
                && let Some(slot) = checked.get_mut(index)
                && let Some(value) = change.check_box_state
            {
                *slot = value;
            }
        }
        let selected: Vec<String> = genres
            .into_iter()
            .zip(checked)
            .filter(|&((_, _), enabled)| enabled)
            .map(|((_, value), _)| value.trim())
            .filter(|value| !value.is_empty())
            .map(label)
            .collect();
        if !selected.is_empty() {
            query.push(' ');
            query.push_str(&selected.join(" "));
        }
    }
}

pub(crate) fn category_query(site: &Site, query: &str, filters: &[FilterChange]) -> String {
    let mut value = String::from("{");
    for category in &site.included_categories {
        let _formatted = write!(value, "label:\"{category}\" ");
    }
    value.push('}');
    for category in site.excluded_categories() {
        value.push('-');
        value.push_str(&label(category));
        value.push(' ');
    }
    if !query.trim().is_empty() {
        value.push_str(query.trim());
    } else if site.has_filters {
        add_filters(&mut value, site, filters);
    }
    value.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn builds_localized_and_custom_filters() {
        let lepoy = site("lepoytl").unwrap();
        let list = filters(&lepoy);
        assert_eq!(list.len(), 4);
        assert!(matches!(
            list.get(2).unwrap(),
            Filter::Select { values, .. } if values == &vec!["Semua", "Ongoing", "Completed"]
        ));
        let query = category_query(
            &lepoy,
            "",
            &[
                FilterChange {
                    position: 2,
                    select_state: Some(1),
                    ..FilterChange::default()
                },
                FilterChange {
                    position: 3,
                    group_change: Some(Box::new(FilterChange {
                        position: 10,
                        check_box_state: Some(true),
                        ..FilterChange::default()
                    })),
                    ..FilterChange::default()
                },
            ],
        );
        assert!(query.contains("label:\"Ongoing\""));
        assert!(query.contains("label:\"shounen\""));
    }
}
