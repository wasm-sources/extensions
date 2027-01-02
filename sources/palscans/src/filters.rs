use ext_common::api::{Filter, FilterChange};
use url::Url;

const TYPE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("Manhwa", Some("manhwa")),
    ("Manga", Some("manga")),
    ("Manhua", Some("manhua")),
    ("Comic", Some("comic")),
];

const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("Ongoing", Some("ongoing")),
    ("Completed", Some("completed")),
    ("Hiatus", Some("hiatus")),
    ("Cancelled", Some("cancelled")),
    ("Dropped", Some("dropped")),
];

const CHAPTERS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("10+", Some("10")),
    ("25+", Some("25")),
    ("50+", Some("50")),
    ("100+", Some("100")),
    ("200+", Some("200")),
];

const RATING_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("6.0+", Some("6")),
    ("7.0+", Some("7")),
    ("8.0+", Some("8")),
    ("9.0+", Some("9")),
];

const SORT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Most popular", Some("popular")),
    ("Latest update", Some("latest")),
    ("Top rated", Some("rating")),
    ("Newest", Some("newest")),
    ("A\u{2013}Z", Some("title")),
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Type", TYPE_OPTIONS),
        select("Status", STATUS_OPTIONS),
        select("Min. chapters", CHAPTERS_OPTIONS),
        select("Min. rating", RATING_OPTIONS),
        select("Sort", SORT_OPTIONS),
    ]
}

fn select(name: &str, options: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn apply_filters(url: &mut Url, filters: &[FilterChange], default_sort: &str) {
    type Spec<'a> = (i32, &'a str, &'a [(&'a str, Option<&'a str>)]);
    let specs: &[Spec<'_>] = &[
        (0, "type", TYPE_OPTIONS),
        (1, "status", STATUS_OPTIONS),
        (2, "minChapters", CHAPTERS_OPTIONS),
        (3, "minRating", RATING_OPTIONS),
        (4, "sort", SORT_OPTIONS),
    ];
    let mut pairs = url.query_pairs_mut();
    for &(pos, param, options) in specs {
        let explicit = filters
            .iter()
            .rev()
            .find(|change| change.position == pos)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok());
        let val = if let Some(idx) = explicit {
            options.get(idx).and_then(|(_, v)| *v)
        } else if pos == 4 {
            Some(default_sort)
        } else {
            options.first().and_then(|(_, v)| *v)
        };
        if let Some(value) = val {
            pairs.append_pair(param, value);
        }
    }
}
