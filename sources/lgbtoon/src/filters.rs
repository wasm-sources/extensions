use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const LATEST: &str = "chapter_updated_at:desc";

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Latest Updates", "chapter_updated_at:desc"),
    ("Trending (7 days)", "views_7d:desc"),
    ("Recently Added", "created_at:desc"),
    ("Most Viewed", "views_total:desc"),
    ("Most Followed", "follows_total:desc"),
];

pub(crate) const SUBGENRES: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Boys' Love", Some("boys-love")),
    ("Girls' Love", Some("girls-love")),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Other", "other"),
];

pub(crate) const TAGS: &[&str] = &[
    "4-Koma",
    "Action",
    "Adaptation",
    "Adult",
    "Adventure",
    "Aliens",
    "Animals",
    "Anthology",
    "Award Winning",
    "Boys' Love",
    "Comedy",
    "Cooking",
    "Crime",
    "Crossdressing",
    "Delinquents",
    "Demons",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Full Color",
    "Genderswap",
    "Ghosts",
    "Girls' Love",
    "Gore",
    "Gyaru",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "Incest",
    "Isekai",
    "Loli",
    "Long Strip",
    "Mafia",
    "Magic",
    "Magical Girls",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Medical",
    "Military",
    "Monster Girls",
    "Monsters",
    "Music",
    "Mystery",
    "Ninja",
    "Office Workers",
    "Official Colored",
    "Oneshot",
    "Philosophical",
    "Police",
    "Post-Apocalyptic",
    "Psychological",
    "Reincarnation",
    "Reverse Harem",
    "Romance",
    "Samurai",
    "School Life",
    "Sci-Fi",
    "Seinen",
    "Self-Published",
    "Sexual Violence",
    "Shota",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Superhero",
    "Supernatural",
    "Survival",
    "Thriller",
    "Time Travel",
    "Traditional Games",
    "Tragedy",
    "Vampires",
    "Video Games",
    "Villainess",
    "Virtual Reality",
    "Web Comic",
    "Wuxia",
    "Yaoi",
    "Yuri",
    "Zombies",
];

pub(crate) const SORT_POSITION: usize = 0;
pub(crate) const SUBGENRE_POSITION: usize = 1;
pub(crate) const TYPE_POSITION: usize = 2;
pub(crate) const TAG_POSITION: usize = 4;

pub(crate) fn subgenre_default(preference: &str) -> i32 {
    let index = SUBGENRES
        .iter()
        .position(|(_, value)| *value == Some(preference) && !preference.is_empty())
        .unwrap_or(0);
    i32::try_from(index).unwrap_or(0)
}

pub(crate) fn build_filters(preference: &str) -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Subgenre".to_owned(),
            values: SUBGENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: subgenre_default(preference),
        },
        Filter::Group {
            name: "Type".to_owned(),
            filters: TYPES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Header {
            name: "Titles need any one of the included tags".to_owned(),
        },
        Filter::Group {
            name: "Tags".to_owned(),
            filters: TAGS
                .iter()
                .map(|tag| Filter::TriState {
                    name: (*tag).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ]
}

fn change_at(changes: &[FilterChange], position: usize) -> Option<&FilterChange> {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
}

pub(crate) fn select_state(changes: &[FilterChange], position: usize, default: usize) -> usize {
    change_at(changes, position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default)
}

pub(crate) fn selected_sort(changes: &[FilterChange]) -> &'static str {
    SORTS
        .get(select_state(changes, SORT_POSITION, 0))
        .map_or(LATEST, |(_, value)| *value)
}

pub(crate) fn selected_subgenre(
    changes: &[FilterChange],
    preference: &str,
) -> Option<&'static str> {
    let default = usize::try_from(subgenre_default(preference)).unwrap_or(0);
    SUBGENRES
        .get(select_state(changes, SUBGENRE_POSITION, default))
        .and_then(|(_, value)| *value)
}

pub(crate) fn selected_types(changes: &[FilterChange]) -> Vec<&'static str> {
    let Some(group) =
        change_at(changes, TYPE_POSITION).and_then(|change| change.group_change.as_deref())
    else {
        return Vec::new();
    };
    if group.check_box_state != Some(true) {
        return Vec::new();
    }
    usize::try_from(group.position)
        .ok()
        .and_then(|index| TYPES.get(index))
        .map_or_else(Vec::new, |(_, value)| vec![*value])
}

pub(crate) fn selected_tags(changes: &[FilterChange], state: TriState) -> Vec<&'static str> {
    let Some(group) =
        change_at(changes, TAG_POSITION).and_then(|change| change.group_change.as_deref())
    else {
        return Vec::new();
    };
    if group.tri_state != Some(state) {
        return Vec::new();
    }
    usize::try_from(group.position)
        .ok()
        .and_then(|index| TAGS.get(index))
        .map_or_else(Vec::new, |tag| vec![*tag])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn builds_five_filters_in_the_original_order() {
        let filters = build_filters("");
        assert_eq!(filters.len(), 5);
        assert!(
            matches!(filters.first().unwrap(), Filter::Select { name, default: 0, .. } if name == "Sort")
        );
        assert!(matches!(
            filters.get(1).unwrap(),
            Filter::Select { default: 0, .. }
        ));
        assert!(matches!(filters.get(2).unwrap(), Filter::Group { name, .. } if name == "Type"));
        assert!(matches!(filters.get(3).unwrap(), Filter::Header { .. }));
        assert!(matches!(filters.get(4).unwrap(), Filter::Group { name, .. } if name == "Tags"));
    }

    #[test]
    fn preselects_the_subgenre_preference() {
        let filters = build_filters("girls-love");
        assert!(matches!(
            filters.get(1).unwrap(),
            Filter::Select { default: 2, .. }
        ));
        assert_eq!(subgenre_default(""), 0);
        assert_eq!(subgenre_default("nope"), 0);
    }

    #[test]
    fn falls_back_to_the_latest_sort() {
        assert_eq!(selected_sort(&[]), LATEST);
        assert_eq!(selected_sort(&[change(0, 1)]), "views_7d:desc");
    }

    #[test]
    fn reads_the_subgenre_from_the_filter_state() {
        assert_eq!(selected_subgenre(&[], ""), None);
        assert_eq!(selected_subgenre(&[change(1, 2)], ""), Some("girls-love"));
        assert_eq!(selected_subgenre(&[], "boys-love"), Some("boys-love"));
    }

    #[test]
    fn collects_the_selected_types_and_tags() {
        let group = |position: i32, check: Option<bool>, tri: Option<TriState>| FilterChange {
            position: i32::try_from(TYPE_POSITION).unwrap_or(0),
            group_change: Some(Box::new(FilterChange {
                position,
                check_box_state: check,
                tri_state: tri,
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            selected_types(&[group(1, Some(true), None)]),
            vec!["manhwa"]
        );
        assert_eq!(selected_types(&[]), Vec::<&str>::new());
        let tags = FilterChange {
            position: i32::try_from(TAG_POSITION).unwrap_or(0),
            group_change: Some(Box::new(FilterChange {
                position: 1,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            selected_tags(std::slice::from_ref(&tags), TriState::Include),
            vec!["Action"]
        );
        assert_eq!(
            selected_tags(&[tags], TriState::Exclude),
            Vec::<&str>::new()
        );
    }
}
