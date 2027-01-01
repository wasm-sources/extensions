use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

pub(crate) const SORT_LABELS: &[&str] = &[
    "Relevance",
    "Latest Updated",
    "Most Viewed",
    "Top Rated",
    "Recently Added",
    "Title",
];

pub(crate) const SORT_KEYS: &[Option<&str>] = &[
    None,
    Some("lastupdate"),
    Some("views"),
    Some("rating"),
    Some("created_at"),
    Some("name"),
];

pub(crate) const TYPE: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Comics", "comics"),
];

pub(crate) const ORIGINAL_LANGUAGES: &[(&str, &str)] = &[
    ("All", ""),
    ("Japanese", "ja"),
    ("Korean", "ko"),
    ("Chinese", "cn"),
    ("English", "en"),
    ("Filipino", "tl"),
    ("French", "fr"),
    ("German", "de"),
    ("Indonesian", "id"),
    ("Italian", "it"),
    ("Malay", "ms"),
    ("Polish", "pl"),
    ("Portuguese (BR)", "pt-br"),
    ("Russian", "ru"),
    ("Spanish", "es"),
    ("Swedish", "sv"),
    ("Thai", "th"),
    ("Vietnamese", "vi"),
];

pub(crate) const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("All", ""),
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
];

pub(crate) const TAG_MODES: &[(&str, &str)] = &[("AND", "AND"), ("OR", "OR")];

pub(crate) const CONTENT: &[(&str, &str)] = &[
    ("Gore", "685148d115e8b86aae68e4f3"),
    ("Sexual Violence", "685146c5f3ed681c80f257e7"),
];

pub(crate) const FORMATS: &[(&str, &str)] = &[
    ("4-Koma", "685148d115e8b86aae68e4ec"),
    ("Adaptation", "685148cf15e8b86aae68e4de"),
    ("Anthology", "685148e915e8b86aae68e558"),
    ("Award Winning", "685148fe15e8b86aae68e5a7"),
    ("Doujinshi", "6851490e15e8b86aae68e5da"),
    ("Fan Colored", "6851498215e8b86aae68e704"),
    ("Full Color", "685148d615e8b86aae68e502"),
    ("Long Strip", "685148d915e8b86aae68e517"),
    ("Official Colored", "6851493515e8b86aae68e64a"),
    ("Oneshot", "685148eb15e8b86aae68e56c"),
    ("Self-Published", "6851492e15e8b86aae68e633"),
    ("Web Comic", "685148d715e8b86aae68e50d"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Action", "685146c5f3ed681c80f257e3"),
    ("Adult", "689371f0a943baf927094f03"),
    ("Adventure", "685146c5f3ed681c80f257e6"),
    ("Boys' Love", "685148ef15e8b86aae68e573"),
    ("Comic", "68ecab8507ec62d87e62780f"),
    ("Comedy", "685146c5f3ed681c80f257e5"),
    ("Crime", "685148da15e8b86aae68e51f"),
    ("Drama", "685148cf15e8b86aae68e4dd"),
    ("Ecchi", "6892a73ba943baf927094e37"),
    ("Fantasy", "685146c5f3ed681c80f257ea"),
    ("Girls' Love", "685148da15e8b86aae68e524"),
    ("Historical", "685148db15e8b86aae68e527"),
    ("Horror", "685148da15e8b86aae68e520"),
    ("Isekai", "685146c5f3ed681c80f257e9"),
    ("Josei(W)", "694cc2d9f8014f5e0a63ac73"),
    ("Magical Girls", "6851490d15e8b86aae68e5d4"),
    ("Manga", "68ecab1e07ec62d87e627806"),
    ("Manhua", "68ecab4807ec62d87e62780b"),
    ("Manhwa", "68ecab3b07ec62d87e627809"),
    ("Mature", "68932d11a943baf927094e7b"),
    ("Mecha", "6851490c15e8b86aae68e5d2"),
    ("Medical", "6851494e15e8b86aae68e66e"),
    ("Mystery", "685148d215e8b86aae68e4f4"),
    ("Philosophical", "685148e215e8b86aae68e544"),
    ("Psychological", "685148d715e8b86aae68e507"),
    ("Revenge", "694cc2d9f8014f5e0a63ac75"),
    ("Romance", "685148cf15e8b86aae68e4db"),
    ("Sci-Fi", "685148cf15e8b86aae68e4da"),
    ("Shoujo(G)", "694cc2d9f8014f5e0a63ac74"),
    ("Shounen Ai", "689f0ab1f2e66744c6091524"),
    ("Slice of Life", "685148d015e8b86aae68e4e3"),
    ("Smut", "689371f2a943baf927094f04"),
    ("Sports", "685148f515e8b86aae68e588"),
    ("Superhero", "6851492915e8b86aae68e61c"),
    ("Thriller", "685148d915e8b86aae68e51e"),
    ("Tragedy", "685148db15e8b86aae68e529"),
    ("User Created", "68932c3ea943baf927094e77"),
    ("Wuxia", "6851490715e8b86aae68e5c3"),
    ("Yaoi", "68932f68a943baf927094eaa"),
    ("Yuri", "6896a885a943baf927094f66"),
];

pub(crate) const THEMES: &[(&str, &str)] = &[
    ("3D", "6a0026ba63a8d384c0a4be13"),
    ("Aliens", "6851490d15e8b86aae68e5d5"),
    ("Animals", "685148e715e8b86aae68e54b"),
    ("Comics", "68bf09ff8fdeab0b6a9bc2b7"),
    ("Cooking", "685148d215e8b86aae68e4f8"),
    ("Crossdressing", "685148df15e8b86aae68e534"),
    ("Delinquents", "685148d915e8b86aae68e519"),
    ("Demons", "685146c5f3ed681c80f257e4"),
    ("Genderswap", "685148d715e8b86aae68e505"),
    ("Ghosts", "685148d615e8b86aae68e501"),
    ("Gyaru", "685148d015e8b86aae68e4e8"),
    ("Harem", "685146c5f3ed681c80f257e8"),
    ("Hentai", "68bfceaf4dbc442a26519889"),
    ("Incest", "685148f215e8b86aae68e584"),
    ("Loli", "685148d715e8b86aae68e506"),
    ("Mafia", "685148d915e8b86aae68e518"),
    ("Magic", "685148d715e8b86aae68e509"),
    ("Manhwa 18+", "68f5f5ce5f29d3c1863dec3a"),
    ("Martial Arts", "6851490615e8b86aae68e5c2"),
    ("Military", "685148e215e8b86aae68e541"),
    ("Monster Girls", "685148db15e8b86aae68e52c"),
    ("Monsters", "685146c5f3ed681c80f257e2"),
    ("Music", "685148d015e8b86aae68e4e4"),
    ("Ninja", "685148d715e8b86aae68e508"),
    ("Office Workers", "685148d315e8b86aae68e4fd"),
    ("Police", "6851498815e8b86aae68e714"),
    ("Post-Apocalyptic", "685148e215e8b86aae68e540"),
    ("Reincarnation", "685146c5f3ed681c80f257e1"),
    ("Reverse Harem", "685148df15e8b86aae68e533"),
    ("Samurai", "6851490415e8b86aae68e5b9"),
    ("School Life", "685148d015e8b86aae68e4e7"),
    ("Seinen", "6a0025c263a8d384c0a4be07"),
    ("Shota", "685148d115e8b86aae68e4ed"),
    ("Supernatural", "685148db15e8b86aae68e528"),
    ("Survival", "685148cf15e8b86aae68e4dc"),
    ("Time Travel", "6851490c15e8b86aae68e5d1"),
    ("Traditional Games", "6851493515e8b86aae68e645"),
    ("Vampires", "685148f915e8b86aae68e597"),
    ("Video Games", "685148e115e8b86aae68e53c"),
    ("Villainess", "6851492115e8b86aae68e602"),
    ("Virtual Reality", "68514a1115e8b86aae68e83e"),
    ("Zombies", "6851490c15e8b86aae68e5d3"),
];

pub(crate) const POSITION_SORT: i32 = 0;
pub(crate) const POSITION_TRANSLATED_LANGUAGE: i32 = 1;
pub(crate) const POSITION_TYPE: i32 = 2;
pub(crate) const POSITION_ORIGINAL_LANGUAGE: i32 = 3;
pub(crate) const POSITION_DEMOGRAPHIC: i32 = 4;
pub(crate) const POSITION_STATUS: i32 = 5;
pub(crate) const POSITION_TAG_MODE: i32 = 6;
pub(crate) const POSITION_CONTENT: i32 = 7;
pub(crate) const POSITION_FORMAT: i32 = 8;
pub(crate) const POSITION_GENRE: i32 = 9;
pub(crate) const POSITION_THEME: i32 = 10;

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sort By".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::CheckBox {
            name: "Only titles with chapters in this language".to_owned(),
            default: true,
        },
        select("Type", TYPE),
        select("Original Language", ORIGINAL_LANGUAGES),
        select("Magazine Demographic", DEMOGRAPHICS),
        select("Publication Status", STATUSES),
        select("Tag Mode", TAG_MODES),
        group("Content", CONTENT),
        group("Format", FORMATS),
        group("Genre", GENRES),
        group("Theme", THEMES),
    ]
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

fn group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

fn change(changes: &[FilterChange], position: i32) -> Option<&FilterChange> {
    changes.iter().find(|change| change.position == position)
}

pub(crate) fn sort_selection(changes: &[FilterChange]) -> Option<SortSelection> {
    change(changes, POSITION_SORT).and_then(|change| change.sort_state)
}

pub(crate) fn sort_key(index: i32) -> Option<&'static str> {
    usize::try_from(index)
        .ok()
        .and_then(|index| SORT_KEYS.get(index).copied().flatten())
}

pub(crate) fn check_box(changes: &[FilterChange], position: i32, default: bool) -> bool {
    change(changes, position)
        .and_then(|change| change.check_box_state)
        .unwrap_or(default)
}

pub(crate) fn select_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Option<String> {
    let state = change(changes, position)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    let index = usize::try_from(state).ok()?;
    options
        .get(index)
        .map(|(_, value)| (*value).to_owned())
        .filter(|value| !value.is_empty())
}

pub(crate) struct TriStates {
    pub included: Vec<String>,
    pub excluded: Vec<String>,
}

pub(crate) fn tri_states(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> TriStates {
    let mut state = vec![TriState::Ignore; options.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.tri_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = value;
        }
    }
    let mut states = TriStates {
        included: Vec::new(),
        excluded: Vec::new(),
    };
    for ((_, id), value) in options.iter().zip(state) {
        match value {
            TriState::Include => states.included.push((*id).to_owned()),
            TriState::Exclude => states.excluded.push((*id).to_owned()),
            TriState::Ignore => {}
        }
    }
    states
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select_change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn reads_the_selected_sort_key_and_order() {
        let selected = FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        let sort = sort_selection(&[selected]).unwrap();
        assert_eq!(sort_key(sort.index), Some("views"));
        assert!(sort.ascending);
        assert_eq!(sort_key(0), None);
        assert_eq!(sort_key(5), Some("name"));
        assert_eq!(sort_key(99), None);
    }

    #[test]
    fn drops_the_all_option_of_a_select() {
        assert_eq!(
            select_value(&[select_change(2, 2)], 2, TYPE).as_deref(),
            Some("manhwa")
        );
        assert_eq!(select_value(&[], 2, TYPE), None);
        assert_eq!(select_value(&[select_change(2, 0)], 2, TYPE), None);
    }

    #[test]
    fn splits_included_and_excluded_ids_in_option_order() {
        let changes = [
            FilterChange {
                position: 9,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 9,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let states = tri_states(&changes, 9, GENRES);
        assert_eq!(states.included, vec!["689371f0a943baf927094f03".to_owned()]);
        assert_eq!(states.excluded, vec!["685146c5f3ed681c80f257e3".to_owned()]);
    }
}
