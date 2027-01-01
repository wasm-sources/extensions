use ext_common::api::{Filter, FilterChange};

pub(crate) const TYPE_POSITION: i32 = 1;
pub(crate) const SORT_POSITION: i32 = 2;
pub(crate) const CATEGORY_POSITION: i32 = 3;
pub(crate) const GENRE_POSITION: i32 = 4;
pub(crate) const STATUS_POSITION: i32 = 5;
pub(crate) const FORMAT_POSITION: i32 = 6;

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Pro and Starter", ""),
    ("Pro", "pro"),
    ("Starter", "starter"),
];

pub(crate) const SORTS: &[(&str, &str)] = &[("Popular", "popular"), ("Recent", "recent")];

pub(crate) const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("Comics", "comics"),
    ("Webtoon", "webtoon"),
    ("BD", "bd"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("All", ""),
    ("Action", "Action"),
    ("Adventure", "Adventure"),
    ("Comedy", "Comedy"),
    ("Cyberpunk", "Cyberpunk"),
    ("Demons", "Demons"),
    ("Drama", "Drama"),
    ("Fantasy", "Fantasy"),
    ("Game", "Game"),
    ("Geek", "Geek"),
    ("Historical", "Historical"),
    ("Horror", "Horror"),
    ("Isekai", "Isekai"),
    ("Kids", "Kids"),
    ("Magic", "Magic"),
    ("Martial Arts", "Martial Arts"),
    ("Mecha", "Mecha"),
    ("Music", "Music"),
    ("Mystery", "Mystery"),
    ("Parody", "Parody"),
    ("Post-Apocalyptic", "Post-Apocalyptic"),
    ("Psychological", "Psychological"),
    ("Romance", "Romance"),
    ("Sci-fi", "Sci-fi"),
    ("School", "School"),
    ("Seinen", "Seinen"),
    ("Shojo", "Shojo"),
    ("Shonen", "Shonen"),
    ("Slice of Life", "Slice of Life"),
    ("Sport", "Sport"),
    ("Supernatural", "Supernatural"),
    ("Super Power", "Super Power"),
    ("Suspense", "Suspense"),
    ("Tragedy", "Tragedy"),
    ("Vampire", "Vampire"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Paused", "paused"),
];

pub(crate) const FORMATS: &[(&str, &str)] =
    &[("All", ""), ("One-shot", "One-shot"), ("Series", "Serie")];

pub(crate) fn build() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filters are ignored with a text search".to_owned(),
        },
        select("Series", TYPES),
        select("Sort by", SORTS),
        select("Category", CATEGORIES),
        select("Genre", GENRES),
        select("Status", STATUSES),
        select("Format", FORMATS),
    ]
}

pub(crate) fn selected(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Option<String> {
    let state = changes
        .iter()
        .find(|change| change.position == position)?
        .select_state?;
    let index = usize::try_from(state).ok()?;
    options.get(index).map(|(_, value)| (*value).to_owned())
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, state: i64) -> FilterChange {
        serde_json::from_str(&format!(
            r#"{{"position":{position},"selectState":{state}}}"#
        ))
        .expect("filter change")
    }

    #[test]
    fn reads_the_selected_value() {
        let changes = vec![change(SORT_POSITION, 1)];
        assert_eq!(
            selected(&changes, SORT_POSITION, SORTS).as_deref(),
            Some("recent")
        );
        assert_eq!(selected(&changes, GENRE_POSITION, GENRES), None);
        let out_of_range = vec![change(GENRE_POSITION, 99)];
        assert_eq!(selected(&out_of_range, GENRE_POSITION, GENRES), None);
    }

    #[test]
    fn builds_every_filter_in_order() {
        let filters = build();
        assert_eq!(filters.len(), 7);
        assert!(
            matches!(filters.get(1).unwrap(), Filter::Select { name, values, .. } if name == "Series" && values.len() == 3)
        );
        assert!(
            matches!(filters.get(4).unwrap(), Filter::Select { name, values, .. } if name == "Genre" && values.len() == GENRES.len())
        );
    }
}
