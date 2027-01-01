use ext_common::api::Filter;

pub(crate) const SORTS: &[(&str, &str)] =
    &[("Popular", "viewsCount:desc"), ("New", "releasedAt:desc")];

pub(crate) const STATUSES: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Ongoing", Some("false")),
    ("Completed", Some("true")),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("romance", "Romance"),
    ("fantasy", "Fantasy"),
    ("action", "Action"),
    ("drama", "Drama"),
    ("thriller", "Thriller"),
    ("sci-fi", "Sci-Fi"),
    ("mystery", "Mystery"),
    ("horror", "Horror"),
    ("supernatural", "Supernatural"),
    ("superhero", "Superhero"),
    ("comedy", "Comedy"),
    ("boys-love", "BL (Boys' Love)"),
    ("girls-love", "GL (Girls' Love)"),
];

#[must_use]
pub(crate) fn genre_name(kind: &str) -> &str {
    GENRES
        .iter()
        .find_map(|(api_type, name)| (*api_type == kind).then_some(*name))
        .unwrap_or(kind)
}

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Genre".to_owned(),
            values: std::iter::once("All")
                .chain(GENRES.iter().map(|(_, name)| *name))
                .map(str::to_owned)
                .collect(),
            default: 0,
        },
    ]
}
