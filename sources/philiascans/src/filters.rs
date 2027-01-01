use ext_common::api::Filter;

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Recently Updated", ""),
    ("Trending", "trending"),
    ("Most Viewed", "views"),
    ("Highest Rating", "rating"),
    ("Alphabetical", "title"),
    ("New Manga", "added"),
];

pub(crate) const ORDERS: &[(&str, &str)] = &[("Descending", "desc"), ("Ascending", "asc")];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Webtoon", "webtoon"),
    ("Comic", "comic"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("On Going", "on_going"),
    ("Completed", "completed"),
    ("On Hold", "on_hold"),
    ("Canceled", "canceled"),
];

fn select(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn group(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[must_use]
pub(crate) fn filter_list(genres: Option<&[(String, String)]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "Note: Search and active filters are applied together".to_owned(),
        },
        select("Sort by", SORTS),
        select("Order by", ORDERS),
        group("Types", TYPES),
        group("Status", STATUSES),
    ];
    if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
        filters.push(Filter::Group {
            name: "Genre".to_owned(),
            filters: genres
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: name.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    filters
}

#[must_use]
pub(crate) fn value_at(values: &[(&'static str, &'static str)], index: usize) -> &'static str {
    values.get(index).map_or("", |(_, value)| *value)
}
