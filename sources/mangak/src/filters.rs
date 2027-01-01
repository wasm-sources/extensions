use std::collections::HashMap;

use ext_common::api::{Filter, FilterChange, TriState};

const HINT: &str = "Tap 'Reset' to load filters";
const PAGE_LIMIT: &str = "24";
const QUERY_LIMIT: usize = 50;
pub(crate) const GENRE_POSITION: i32 = 12;
const TAG_POSITION: i32 = 10;

type Options = &'static [(&'static str, &'static str)];

const SORT: Options = &[
    ("Best Match", ""),
    ("Most Followed", "popular"),
    ("Latest Updated", "latest"),
    ("Recently Added", "newest"),
    ("Highest Rating", "rating"),
    ("Most Viewed: Today", "views_today"),
    ("Most Viewed: 7 Days", "views_7days"),
    ("Most Viewed: 30 Days", "views_30days"),
    ("Most Viewed: All Time", "views"),
    ("Most Bookmarks", "bookmarks"),
    ("Most Discussed", "comments"),
    ("Most Reviews", "reviews"),
    ("Most Chapters", "chapters"),
];

const CONTENT_RATING: Options = &[
    ("Any", ""),
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
    ("Pornographic", "pornographic"),
];

const STATUS: Options = &[
    ("Any", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];

const TYPE: Options = &[
    ("Any", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

const DEMOGRAPHIC: Options = &[
    ("Any", ""),
    ("Boy (Shounen + Seinen)", "shounen,seinen"),
    ("Girl (Shoujo + Josei)", "shoujo,josei"),
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
];

const FORMAT: Options = &[
    ("Any", ""),
    ("Oneshot", "oneshot"),
    ("Adaptation", "adaptation"),
];

const SELECTS: [(&str, &str, Options); 6] = [
    ("Sort By", "sort", SORT),
    ("Content Rating", "content_rating", CONTENT_RATING),
    ("Status", "status", STATUS),
    ("Type", "type", TYPE),
    ("Demographics", "demographic", DEMOGRAPHIC),
    ("Format", "format", FORMAT),
];

const TEXTS: [(i32, &str, &str, bool); 4] = [
    (7, "Author", "author", true),
    (8, "Min Chapters", "min_ch", false),
    (9, "Max Chapters", "max_ch", false),
    (10, "Tag", "tag", true),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Genre {
    pub name: String,
    pub slug: String,
}

pub(crate) fn filter_list(genres: Option<&[Genre]>, excluded: &[String]) -> Vec<Filter> {
    let mut filters: Vec<Filter> = SELECTS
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
    filters.push(separator());
    filters.extend(TEXTS.iter().map(|(_, name, _, _)| Filter::Text {
        name: (*name).to_owned(),
        default: String::new(),
    }));
    match genres {
        None => {
            filters.push(separator());
            filters.push(Filter::Header {
                name: HINT.to_owned(),
            });
        }
        Some(genres) if !genres.is_empty() => {
            filters.push(separator());
            filters.push(Filter::Group {
                name: "Genres".to_owned(),
                filters: genres
                    .iter()
                    .map(|genre| Filter::TriState {
                        name: genre.name.clone(),
                        default: default_state(excluded, &genre.slug),
                    })
                    .collect(),
            });
        }
        Some(_) => {}
    }
    filters
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

pub(crate) fn list_params(
    sort: &str,
    page: i32,
    excluded: &[String],
) -> Vec<(&'static str, String)> {
    let mut params = vec![
        ("sort", sort.to_owned()),
        ("page", page.to_string()),
        ("limit", PAGE_LIMIT.to_owned()),
    ];
    push_exclude(&mut params, excluded);
    params
}

pub(crate) fn search_params(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    genres: &[Genre],
    excluded: &[String],
    drop_tag: bool,
) -> Vec<(&'static str, String)> {
    let mut params = vec![("page", page.to_string()), ("limit", PAGE_LIMIT.to_owned())];
    let query = query.trim();
    if !query.is_empty() {
        params.push(("q", query.chars().take(QUERY_LIMIT).collect()));
    }
    for (position, (_, param, options)) in SELECTS.iter().enumerate() {
        let index = i32::try_from(position).unwrap_or(i32::MAX);
        if let Some(value) = selected(changes, index, options) {
            params.push((param, value));
        }
    }
    for (position, _, param, slug) in TEXTS {
        if position == TAG_POSITION && drop_tag && !query.is_empty() {
            continue;
        }
        let Some(value) = text_value(changes, position).filter(|value| !value.trim().is_empty())
        else {
            continue;
        };
        params.push((param, if slug { to_slug(&value) } else { value }));
    }
    let (included, excluded) = genre_selection(genres, changes, excluded);
    if !included.is_empty() {
        params.push(("genres", included.join(",")));
    }
    push_exclude(&mut params, &excluded);
    params
}

fn push_exclude(params: &mut Vec<(&'static str, String)>, excluded: &[String]) {
    if !excluded.is_empty() {
        params.push(("exclude", excluded.join(",")));
    }
}

fn selected(changes: &[FilterChange], position: i32, options: Options) -> Option<String> {
    let change = changes
        .iter()
        .rev()
        .find(|change| change.position == position);
    let index = change
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map(|(_, value)| (*value).to_owned())
        .filter(|value| !value.is_empty())
}

fn text_value(changes: &[FilterChange], position: i32) -> Option<String> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
}

fn default_state(excluded: &[String], slug: &str) -> TriState {
    if excluded.iter().any(|excluded| excluded == slug) {
        TriState::Exclude
    } else {
        TriState::Ignore
    }
}

fn genre_overrides(changes: &[FilterChange]) -> HashMap<usize, TriState> {
    changes
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
        .filter_map(|change| change.group_change.as_deref())
        .filter_map(|inner| {
            let index = usize::try_from(inner.position).ok()?;
            Some((index, inner.tri_state?))
        })
        .collect()
}

fn genre_selection(
    genres: &[Genre],
    changes: &[FilterChange],
    excluded: &[String],
) -> (Vec<String>, Vec<String>) {
    let overrides = genre_overrides(changes);
    let mut included = Vec::new();
    let mut excluded = excluded.to_vec();
    for (index, genre) in genres.iter().enumerate() {
        let state = overrides
            .get(&index)
            .copied()
            .unwrap_or_else(|| default_state(&excluded, &genre.slug));
        match state {
            TriState::Include => {
                included.push(genre.slug.clone());
                excluded.retain(|slug| *slug != genre.slug);
            }
            TriState::Exclude => {
                if !excluded.contains(&genre.slug) {
                    excluded.push(genre.slug.clone());
                }
            }
            TriState::Ignore => {}
        }
    }
    (included, excluded)
}

pub(crate) fn to_slug(text: &str) -> String {
    let kept: String = text
        .to_lowercase()
        .chars()
        .filter(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || c.is_ascii_whitespace()
        })
        .collect();
    let mut slug = String::new();
    let mut in_space = false;
    for c in kept.trim().chars() {
        if c.is_ascii_whitespace() {
            if !in_space {
                slug.push('-');
            }
            in_space = true;
        } else {
            slug.push(c);
            in_space = false;
        }
    }
    slug
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_drop_symbols_and_join_words() {
        assert_eq!(to_slug("  Boys Love!! "), "boys-love");
        assert_eq!(to_slug("Sci Fi"), "sci-fi");
    }

    #[test]
    fn filter_list_shows_the_hint_until_genres_load() {
        let filters = filter_list(None, &[]);
        assert_eq!(filters.len(), 13);
        assert!(matches!(filters.last(), Some(Filter::Header { name }) if name == HINT));
    }
}
