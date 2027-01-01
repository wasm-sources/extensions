use std::fmt::Write;

use ext_common::api::{Filter, FilterChange, SourceError};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

use crate::parse::{Document, own_attribute, selector, text};
use crate::{ROOT, YaoiMangaOnline, site_url};

const LANGUAGE_TAGS: &[&str] = &[
    "english-yaoi",
    "spanish",
    "japanese-yaoi",
    "korean",
    "chinese-yaoi",
];

#[derive(Default)]
pub(crate) struct FilterCache {
    data: Option<FilterData>,
    fetched_at: i64,
    attempts: u8,
}

struct FilterData {
    categories: Vec<Choice>,
    tags: Vec<Choice>,
}

struct Choice {
    name: String,
    value: String,
}

impl YaoiMangaOnline {
    async fn refresh_filters(&self, cache: &mut FilterCache) {
        let now = (self.now)();
        let fresh = cache.data.is_some() && now.saturating_sub(cache.fetched_at) <= 259_200_000;
        if fresh || cache.attempts >= 3 {
            return;
        }
        cache.attempts += 1;
        if let Ok(doc) = self.document(ROOT, true).await
            && let Ok(data) = FilterData::parse(&doc, self.language_tag.is_some())
        {
            cache.data = Some(data);
            cache.fetched_at = now;
            cache.attempts = 0;
        }
    }

    pub async fn filter_list(&self) -> Vec<Filter> {
        let mut cache = self.filters.lock().await;
        let visible = cache.data.as_ref().map_or_else(
            || {
                let hint = match self.info.lang.as_str() {
                    "es" => "Pulse 'Restablecer' para cargar los filtros",
                    "ja" => "「リセット」をタップしてフィルターを読み込む",
                    _ => "Tap 'Reset' to load filters",
                };
                vec![Filter::Header {
                    name: hint.to_owned(),
                }]
            },
            FilterData::list,
        );
        self.refresh_filters(&mut cache).await;
        drop(cache);
        visible
    }

    pub async fn filtered_url(&self, page: i32, query: &str, changes: &[FilterChange]) -> String {
        if changes.is_empty() {
            return search_url(page, query, None, self.language_tag);
        }
        let mut cache = self.filters.lock().await;
        if cache.data.is_none() {
            self.refresh_filters(&mut cache).await;
        }
        let mut tags: Vec<_> = self.language_tag.into_iter().collect();
        let category = cache.data.as_ref().and_then(|data| {
            tags.extend(data.selected_tags(changes));
            data.selected_category(changes)
        });
        let url = search_url(page, query, category, tags);
        drop(cache);
        url
    }
}

impl FilterData {
    fn parse(doc: &Document, localized: bool) -> Result<Self, SourceError> {
        let categories = doc
            .html
            .select(&selector("select#cat option:not([value='-1'])")?)
            .filter_map(|el| {
                let value = own_attribute(el, "value");
                if matches!(value, "3017" | "2009") {
                    return None;
                }
                let name = text(el);
                let name = name
                    .rsplit_once('(')
                    .map_or(name.as_str(), |(before, _)| before);
                Some(Choice {
                    name: name.trim().to_owned(),
                    value: value.to_owned(),
                })
            })
            .collect();
        let mut tags = Vec::new();
        for tag in doc.html.select(&selector(".tagcloud a")?) {
            let url = Url::parse(&doc.abs_url(tag, "href")).map_err(crate::parse::other)?;
            let slug = url
                .path_segments()
                .and_then(|mut segments| segments.nth(1))
                .ok_or_else(|| crate::parse::other("missing tag slug"))?;
            let slug = percent_encoding::percent_decode_str(slug).decode_utf8_lossy();
            if !localized || !LANGUAGE_TAGS.contains(&slug.as_ref()) {
                tags.push(Choice {
                    name: text(tag),
                    value: slug.into_owned(),
                });
            }
        }
        Ok(Self { categories, tags })
    }

    fn list(&self) -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Category".to_owned(),
                values: std::iter::once("All".to_owned())
                    .chain(self.categories.iter().map(|choice| choice.name.clone()))
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Tags".to_owned(),
                filters: self
                    .tags
                    .iter()
                    .map(|tag| Filter::CheckBox {
                        name: tag.name.clone(),
                        default: false,
                    })
                    .collect(),
            },
        ]
    }

    fn selected_category(&self, changes: &[FilterChange]) -> Option<&str> {
        let state = changes
            .iter()
            .filter(|change| change.position == 0)
            .filter_map(|change| change.select_state)
            .next_back()?;
        let index = usize::try_from(state).ok()?.checked_sub(1)?;
        self.categories
            .get(index)
            .map(|choice| choice.value.as_str())
    }

    fn selected_tags(&self, changes: &[FilterChange]) -> Vec<&str> {
        let mut states = vec![false; self.tags.len()];
        for change in changes.iter().filter(|change| change.position == 1) {
            if let Some(inner) = change.group_change.as_deref()
                && let Ok(index) = usize::try_from(inner.position)
                && let Some(state) = states.get_mut(index)
                && let Some(value) = inner.check_box_state
            {
                *state = value;
            }
        }
        self.tags
            .iter()
            .zip(states)
            .filter_map(|(tag, selected)| selected.then_some(tag.value.as_str()))
            .collect()
    }
}

pub(crate) fn popular_url(tag: Option<&str>, page: i32) -> String {
    let mut url = ROOT.to_owned();
    if let Some(tag) = tag {
        let _formatted = write!(url, "tag/{tag}/");
    }
    if page > 1 {
        let _formatted = write!(url, "page/{page}/");
    }
    url
}

fn search_url<'a>(
    page: i32,
    query: &str,
    category: Option<&str>,
    tags: impl IntoIterator<Item = &'a str>,
) -> String {
    let mut url = site_url(&format!("/page/{page}/?s={}", query_param(query)));
    if let Some(category) = category {
        let _formatted = write!(url, "&cat={}", query_param(category));
    }
    let tags = tags.into_iter().collect::<Vec<_>>().join("+");
    if !tags.is_empty() {
        let _formatted = write!(url, "&tag={}", query_param(&tags));
    }
    url
}

fn query_param(value: &str) -> impl std::fmt::Display + '_ {
    const QUERY: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'*');
    utf8_percent_encode(value, QUERY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_paged_and_filtered_urls() {
        assert_eq!(popular_url(None, 1), ROOT);
        assert_eq!(
            popular_url(Some("language"), 3),
            format!("{ROOT}tag/language/page/3/")
        );
        assert_eq!(
            search_url(1, "a + b&é", Some("7"), ["language", "tag-one"]),
            format!("{ROOT}page/1/?s=a%20%2B%20b%26%C3%A9&cat=7&tag=language%2Btag-one")
        );
    }
}
