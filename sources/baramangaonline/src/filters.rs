use ext_common::api::Filter;

pub(crate) const LANGUAGES: &[(&str, i32)] = &[
    ("Chinese", 36),
    ("English", 3),
    ("Filipino", 716),
    ("French", 63),
    ("Hungarian", 786),
    ("Indonesian", 471),
    ("Italian", 502),
    ("Japanese", 4),
    ("Korean", 71),
    ("Portuguese", 188),
    ("Russian", 400),
    ("Spanish", 61),
    ("Swedish", 493),
    ("Thai", 73),
    ("Vietnamese", 127),
];

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Language".to_owned(),
            values: std::iter::once("All")
                .chain(LANGUAGES.iter().map(|(name, _)| *name))
                .map(str::to_owned)
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Category".to_owned(),
            values: std::iter::once("All")
                .chain(crate::dto::TYPES.iter().map(|(name, _)| *name))
                .map(str::to_owned)
                .collect(),
            default: 0,
        },
    ]
}
