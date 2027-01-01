use ext_common::api::Filter;

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Death Game", "death-game"),
    ("Psychological", "psychological"),
    ("Boys Love", "boys-love"),
    ("Suspense", "suspense"),
    ("Military", "military"),
    ("Rom-Com", "rom-com"),
    ("Mystery", "mystery"),
    ("Adventure", "adventure"),
    ("Drama", "drama"),
    ("Slice of Life", "slice-of-life"),
    ("Girls Love", "girls-love"),
    ("Sports", "sports"),
    ("Dark Drama", "dark-drama"),
    ("Sci-Fi", "sci-fi"),
    ("Isekai", "isekai"),
    ("Action", "action"),
    ("Fantasy", "fantasy"),
    ("Horror", "horror"),
    ("Romance", "romance"),
    ("Comedy", "comedy"),
];

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Select {
            name: "Genre mode".to_owned(),
            values: ["AND", "OR"]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

#[must_use]
pub(crate) fn genre_value(index: usize) -> Option<&'static str> {
    GENRES.get(index).map(|(_, value)| *value)
}
