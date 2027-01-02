use ext_common::api::{Filter, FilterChange};
use url::Url;

use crate::dto::GenreOption;

const SORT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Latest", None),
    ("Top rated", Some("rating_desc")),
    ("Title A-Z", Some("title_asc")),
    ("Title Z-A", Some("title_desc")),
    ("Newest", Some("created_desc")),
    ("Oldest", Some("created_asc")),
];

const TYPE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any type", None),
    ("Manga", Some("manga")),
    ("Manhwa", Some("manhwa")),
    ("Manhua", Some("manhua")),
    ("Webtoon", Some("webtoon")),
];

const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any status", None),
    ("Ongoing", Some("ongoing")),
    ("Completed", Some("completed")),
    ("Hiatus", Some("hiatus")),
    ("Dropped", Some("dropped")),
];

pub(crate) fn filter_list(genres: Option<&[GenreOption]>) -> Vec<Filter> {
    let mut filters = vec![select("Sort", SORT_OPTIONS)];
    if let Some(genres) = genres {
        let mut values = vec!["All genres".to_owned()];
        values.extend(genres.iter().map(|g| g.name.clone()));
        filters.push(Filter::Select {
            name: "Genre".to_owned(),
            values,
            default: 0,
        });
    }
    filters.push(select("Type", TYPE_OPTIONS));
    filters.push(select("Status", STATUS_OPTIONS));
    if genres.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
    }
    filters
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

pub(crate) fn apply_filters(
    url: &mut Url,
    filters: &[FilterChange],
    genres: Option<&[GenreOption]>,
) {
    let mut pairs = url.query_pairs_mut();
    if let Some(idx) = selected_index(filters, 0)
        && let Some((_, Some(val))) = SORT_OPTIONS.get(idx)
    {
        pairs.append_pair("sort", val);
    }
    let (type_pos, status_pos) = if let Some(genres) = genres {
        if let Some(idx) = selected_index(filters, 1)
            && idx > 0
            && let Some(genre) = genres.get(idx - 1)
        {
            pairs.append_pair("genre", &genre.slug);
        }
        (2, 3)
    } else {
        (1, 2)
    };
    if let Some(idx) = selected_index(filters, type_pos)
        && let Some((_, Some(val))) = TYPE_OPTIONS.get(idx)
    {
        pairs.append_pair("type", val);
    }
    if let Some(idx) = selected_index(filters, status_pos)
        && let Some((_, Some(val))) = STATUS_OPTIONS.get(idx)
    {
        pairs.append_pair("status", val);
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
