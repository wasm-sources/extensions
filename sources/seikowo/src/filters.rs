pub const STATUS: &[(&str, Option<&str>)] = &[
    ("All Status", None),
    ("Completed", Some("Status_Completed")),
    ("Ongoing", Some("Status_Ongoing")),
];

pub const SORT: &[(&str, &str)] = &[
    ("Latest Updates", "updated"),
    ("Recently Added", "published"),
    ("Title A-Z", "title"),
    ("Most Comments", "popular"),
];

pub fn status_value(state: usize) -> Option<String> {
    STATUS
        .get(state)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

pub fn sort_value(state: usize) -> String {
    SORT.get(state)
        .map_or_else(|| "updated".to_owned(), |(_, value)| (*value).to_owned())
}
