use ext_common::api::{Filter, FilterChange};
use url::Url;

pub(crate) const DEFAULT_SORT: &str = "updated";
pub(crate) const POPULAR_SORT: &str = "popular";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Recently updated", "updated"),
    ("Recently added", "added"),
    ("Most viewed", "popular"),
    ("Most chapters", "chapters"),
    ("Title A-Z", "title"),
    ("Title Z-A", "title_desc"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Any status", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];

pub(crate) fn filter_list(genres: Option<&[(String, String)]>) -> Vec<Filter> {
    let mut filters = vec![
        select("Sort by", SORT_OPTIONS),
        select("Status", STATUS_OPTIONS),
    ];
    if let Some(genres) = genres {
        filters.push(Filter::Select {
            name: "Genre".to_owned(),
            values: genres.iter().map(|(label, _)| label.clone()).collect(),
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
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

pub(crate) fn apply_filters(
    url: &mut Url,
    filters: &[FilterChange],
    genres: Option<&[(String, String)]>,
    default_sort: &str,
) {
    let mut pairs = url.query_pairs_mut();
    let sort_val = selected_index(filters, 0)
        .and_then(|idx| SORT_OPTIONS.get(idx).map(|(_, v)| *v))
        .unwrap_or(default_sort);
    if !sort_val.is_empty() {
        pairs.append_pair("sort", sort_val);
    }
    if let Some(idx) = selected_index(filters, 1)
        && let Some((_, val)) = STATUS_OPTIONS.get(idx)
        && !val.is_empty()
    {
        pairs.append_pair("status", val);
    }
    if let Some(genres) = genres
        && let Some(idx) = selected_index(filters, 2)
        && let Some((_, val)) = genres.get(idx)
        && !val.is_empty()
    {
        pairs.append_pair("genre", val);
    }
}

fn selected_index(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}
