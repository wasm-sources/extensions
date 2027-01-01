use ext_common::api::{Filter, FilterChange, SortSelection, TriState};
pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];
pub(crate) const AGES: &[(&str, &str)] = &[
    ("For all", "all_ages"),
    ("13+", "teen_13"),
    ("15+", "teen_15"),
    ("16+", "teen_16"),
    ("18+", "mature_18"),
    ("21+", "adult_21"),
];
const STATUS: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("On hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
];
const SORTS: &[(&str, &str)] = &[
    ("Novelty", "latest"),
    ("Number of chapters", "chapters"),
    ("Last update", "updated"),
    ("Popularity", "popularity"),
    ("Rating", "rating"),
    ("Number of votes", "votes"),
    ("Likes", "likes"),
    ("Bookmarks", "bookmarks"),
    ("Views", "views"),
];
const SORT: SortSelection = SortSelection {
    index: 3,
    ascending: false,
};
fn group(name: &str, values: &[(&str, &str)], tri: bool) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: values
            .iter()
            .map(|(s, _)| {
                if tri {
                    Filter::TriState {
                        name: (*s).into(),
                        default: TriState::Ignore,
                    }
                } else {
                    Filter::CheckBox {
                        name: (*s).into(),
                        default: false,
                    }
                }
            })
            .collect(),
    }
}
pub(crate) fn list(genres: &[String], year: i32) -> Vec<Filter> {
    let mut out = vec![Filter::Sort {
        name: "Sort".into(),
        values: SORTS.iter().map(|p| p.0.into()).collect(),
        default: Some(SORT),
    }];
    if !genres.is_empty() {
        out.push(group(
            "Genres",
            &genres
                .iter()
                .map(|s| (s.as_str(), s.as_str()))
                .collect::<Vec<_>>(),
            true,
        ));
    }
    out.extend([
        group("Type", TYPES, true),
        group("Status", STATUS, false),
        group("Age rating", AGES, false),
        Filter::Select {
            name: "Release year".into(),
            values: std::iter::once("Any year".into())
                .chain((1950..=year).rev().map(|v| v.to_string()))
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Minimum rating".into(),
            values: ["Any", "5+", "6+", "7+", "8+", "9+"]
                .map(String::from)
                .to_vec(),
            default: 0,
        },
    ]);
    for name in ["Chapters from", "Chapters to"] {
        out.push(Filter::Text {
            name: name.into(),
            default: String::new(),
        });
    }
    if genres.is_empty() {
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: "Tap 'Reset' to load filters".into(),
        });
    }
    out
}
pub(crate) fn path(query: &str, changes: &[FilterChange], genres: &[String], year: i32) -> String {
    let mut args = url::form_urlencoded::Serializer::new(String::new());
    args.append_pair("limit", "50");
    if !query.trim().is_empty() {
        args.append_pair("q", query.trim());
    }
    let change = |pos| changes.iter().rev().find(|c| c.position == pos);
    let sort = change(0).and_then(|c| c.sort_state).unwrap_or(SORT);
    let key = usize::try_from(sort.index)
        .ok()
        .and_then(|i| SORTS.get(i))
        .map_or("popularity", |p| p.1);
    args.append_pair("sort", key);
    if sort.ascending {
        args.append_pair("dir", "asc");
    }
    let offset = i32::from(!genres.is_empty());
    let genre_options = genres
        .iter()
        .map(|v| (v.as_str(), v.as_str()))
        .collect::<Vec<_>>();
    for (pos, key, exclude, items) in [
        (1, "genre", "excludeGenre", genre_options.as_slice()),
        (1 + offset, "type", "excludeType", TYPES),
        (2 + offset, "status", "", STATUS),
        (3 + offset, "ageRating", "", AGES),
    ] {
        let mut included = Vec::new();
        let mut excluded = Vec::new();
        for (i, (_, id)) in items.iter().enumerate() {
            if let Some(inner) = changes
                .iter()
                .rev()
                .filter(|c| c.position == pos)
                .filter_map(|c| c.group_change.as_deref())
                .find(|c| usize::try_from(c.position) == Ok(i))
            {
                if inner.check_box_state == Some(true)
                    || matches!(inner.tri_state, Some(TriState::Include))
                {
                    included.push(*id);
                }
                if !exclude.is_empty() && matches!(inner.tri_state, Some(TriState::Exclude)) {
                    excluded.push(*id);
                }
            }
        }
        if !included.is_empty() {
            args.append_pair(key, &included.join(", "));
        }
        if !excluded.is_empty() {
            args.append_pair(exclude, &excluded.join(", "));
        }
    }
    if let Some(n) = change(4 + offset)
        .and_then(|c| c.select_state)
        .filter(|n| *n > 0 && *n <= year - 1949)
    {
        args.append_pair("year", &(year + 1 - n).to_string());
    }
    if let Some(n @ 1..=5) = change(5 + offset).and_then(|c| c.select_state) {
        args.append_pair("minRating", &(n + 4).to_string());
    }
    for (pos, key) in [(6, "minChapters"), (7, "maxChapters")] {
        if let Some(n) =
            change(pos + offset).and_then(|c| c.text_state.as_ref()?.trim().parse::<i32>().ok())
        {
            args.append_pair(key, &n.to_string());
        }
    }
    format!("series?{}", args.finish().replace('+', "%20"))
}
