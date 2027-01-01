use ext_common::api::{Filter, FilterChange};

const GENRES: &[&str] = &[
    "Action",
    "Adult",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Mystery",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-Fi",
    "Seinen",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Superhero",
    "Supernatural",
    "Thriller",
    "Tragedy",
    "Yaoi",
    "Yuri",
];
const TYPES: &[(&str, &str)] = &[
    ("All types", "all"),
    ("Manga", "manga"),
    ("All webtoons", "webtoon"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];
const STATUS: &[(&str, &str)] = &[
    ("Any status", ""),
    ("Ongoing", "ONGOING"),
    ("Completed", "COMPLETED"),
    ("On hiatus", "ON_HIATUS"),
    ("Cancelled", "CANCELLED"),
];
const SORT: &[(&str, &str)] = &[
    ("Default", ""),
    ("Latest updated", "latest"),
    ("Recently added", "added"),
    ("Title A–Z", "title"),
];

fn select(name: &str, items: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: items.iter().map(|(s, _)| (*s).into()).collect(),
        default: 0,
    }
}

pub(crate) fn list() -> Vec<Filter> {
    vec![
        select("Type", TYPES),
        Filter::Group {
            name: "Genres".into(),
            filters: GENRES
                .iter()
                .map(|s| Filter::CheckBox {
                    name: (*s).into(),
                    default: false,
                })
                .collect(),
        },
        select("Status", STATUS),
        select("Sort", SORT),
        Filter::Text {
            name: "Minimum chapters".into(),
            default: String::new(),
        },
        Filter::Text {
            name: "Author".into(),
            default: String::new(),
        },
    ]
}

pub(crate) fn input(changes: &[FilterChange], position: i32) -> Option<&str> {
    changes
        .iter()
        .rev()
        .find(|f| f.position == position)?
        .text_state
        .as_deref()
}

pub(crate) fn params(query: &str, changes: &[FilterChange]) -> Vec<(&'static str, String)> {
    let selected = |pos, values: &[(&str, &'static str)]| {
        changes
            .iter()
            .rev()
            .find(|f| f.position == pos)
            .and_then(|f| f.select_state)
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| values.get(i))
            .or_else(|| values.first())
            .map_or("", |pair| pair.1)
    };
    let mut result = vec![];
    if !query.is_empty() {
        result.push(("q", query.into()));
    }
    let kind = selected(0, TYPES);
    if matches!(kind, "manhwa" | "manhua") {
        result.push(("kind", "webtoon".into()));
        result.push(("format", kind.into()));
    } else {
        result.push(("kind", kind.into()));
    }
    let mut checked = [false; GENRES.len()];
    for change in changes.iter().filter(|f| f.position == 1) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(state) = inner.check_box_state
            && let Ok(i) = usize::try_from(inner.position)
            && let Some(slot) = checked.get_mut(i)
        {
            *slot = state;
        }
    }
    for (genre, enabled) in GENRES.iter().zip(checked) {
        if enabled {
            result.push(("genre", (*genre).into()));
        }
    }
    for (key, value) in [("status", selected(2, STATUS)), ("sort", selected(3, SORT))] {
        if !value.is_empty() {
            result.push((key, value.into()));
        }
    }
    if let Some(min) = input(changes, 4).and_then(|s| s.parse::<i32>().ok()) {
        result.push(("min", min.to_string()));
    }
    result
}
