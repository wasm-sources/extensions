use ext_common::api::{Filter, FilterChange};
use url::Url;

const SORT_OPTIONS: &[(&str, &str)] = &[("Popular", "popular"), ("Newest", "newest")];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];

const LANGUAGE_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("English", "en"),
    ("Hindi", "hi"),
    ("Hinglish", "hinglish"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Action", "Action"),
    ("Adventure", "Adventure"),
    ("Comedy", "Comedy"),
    ("Drama", "Drama"),
    ("Fantasy", "Fantasy"),
    ("Historical", "Historical"),
    ("Horror", "Horror"),
    ("Martial Arts", "Martial Arts"),
    ("Mystery", "Mystery"),
    ("Mythology", "Mythology"),
    ("Philosophy", "Philosophy"),
    ("Psychological", "Psychological"),
    ("Romance", "Romance"),
    ("School Life", "School Life"),
    ("Sci-Fi", "Sci-Fi"),
    ("Slice of Life", "Slice of Life"),
    ("Supernatural", "Supernatural"),
    ("Thriller", "Thriller"),
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select_filter("Sort", SORT_OPTIONS),
        select_filter("Status", STATUS_OPTIONS),
        select_filter("Language", LANGUAGE_OPTIONS),
        select_filter("Genre", GENRE_OPTIONS),
    ]
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn apply_filters(url: &mut Url, filters: &[FilterChange]) {
    type Spec<'a> = (i32, &'a str, &'a [(&'a str, &'a str)]);
    let specs: &[Spec<'_>] = &[
        (0, "sort", SORT_OPTIONS),
        (1, "status", STATUS_OPTIONS),
        (2, "language", LANGUAGE_OPTIONS),
        (3, "genre", GENRE_OPTIONS),
    ];
    let mut pairs = url.query_pairs_mut();
    for (pos, param, options) in specs {
        let index = filters
            .iter()
            .rev()
            .find(|change| change.position == *pos)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        if let Some((_, value)) = options.get(index)
            && !value.is_empty()
        {
            pairs.append_pair(param, value);
        }
    }
}
