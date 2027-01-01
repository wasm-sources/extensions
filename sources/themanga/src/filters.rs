use ext_common::api::{Filter, FilterChange};

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("4-Koma", "4-koma"),
    ("Action", "action"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Aliens", "aliens"),
    ("Animals", "animals"),
    ("Anthology", "anthology"),
    ("Comedy", "comedy"),
    ("Cooking", "cooking"),
    ("Crime", "crime"),
    ("Crossdressing", "crossdressing"),
    ("Delinquents", "delinquents"),
    ("Demon", "demon"),
    ("Demons", "demons"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Game", "game"),
    ("Gender Bender", "gender-bender"),
    ("Genderswap", "genderswap"),
    ("Ghosts", "ghosts"),
    ("Gore", "gore"),
    ("Gyaru", "gyaru"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Incest", "incest"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Loli", "loli"),
    ("Mafia", "mafia"),
    ("Magic", "magic"),
    ("Magical Girls", "magical-girls"),
    ("Martial Art", "martial-art"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Medical", "medical"),
    ("Military", "military"),
    ("Monster", "monster"),
    ("Monster Girls", "monster-girls"),
    ("Monsters", "monsters"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Ninja", "ninja"),
    ("Office Workers", "office-workers"),
    ("Oneshot", "oneshot"),
    ("Philosophical", "philosophical"),
    ("Police", "police"),
    ("Psychological", "psychological"),
    ("Regression", "regression"),
    ("Reincarnation", "reincarnation"),
    ("Reverse Harem", "reverse-harem"),
    ("Romance", "romance"),
    ("Samurai", "samurai"),
    ("School", "school"),
    ("School Life", "school-life"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Sexual Violence", "sexual-violence"),
    ("Shotacon", "shotacon"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Super Power", "super-power"),
    ("Supernatural", "supernatural"),
    ("Survival", "survival"),
    ("Suspense", "suspense"),
    ("System", "system"),
    ("Thriller", "thriller"),
    ("Time Travel", "time-travel"),
    ("Tragedy", "tragedy"),
    ("Urban", "urban"),
    ("Vampire", "vampire"),
    ("Video Games", "video-games"),
    ("Villainess", "villainess"),
    ("Virtual Reality", "virtual-reality"),
    ("Web Comic", "web-comic"),
    ("Webtoons", "webtoons"),
    ("Yuri", "yuri"),
    ("Zombies", "zombies"),
];

const TEXT_FILTERS: &[(&str, &str)] = &[
    ("Minimum Rating", "rating_min"),
    ("Year", "year"),
    ("Author", "author"),
    ("Artist", "artist"),
    ("Type", "type"),
];

const STATUS_POSITION: i32 = 0;
const GENRE_POSITION: i32 = 1;
const OTHER_POSITION: i32 = 3;

pub(crate) struct SearchParams {
    pub status: String,
    pub genre: String,
    pub others: Vec<(&'static str, String)>,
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

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Status", STATUS_OPTIONS),
        select("Genre", GENRE_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Other filters".to_owned(),
            filters: TEXT_FILTERS
                .iter()
                .map(|(name, _)| Filter::Text {
                    name: (*name).to_owned(),
                    default: String::new(),
                })
                .collect(),
        },
    ]
}

#[must_use]
pub(crate) fn search_params(changes: &[FilterChange]) -> SearchParams {
    let mut params = SearchParams {
        status: String::new(),
        genre: String::new(),
        others: TEXT_FILTERS
            .iter()
            .map(|(_, query)| (*query, String::new()))
            .collect(),
    };
    for change in changes {
        match change.position {
            STATUS_POSITION => params.status = select_value(STATUS_OPTIONS, change),
            GENRE_POSITION => params.genre = select_value(GENRE_OPTIONS, change),
            OTHER_POSITION => apply_other(&mut params.others, change),
            _ => {}
        }
    }
    params
}

fn select_value(options: &[(&str, &str)], change: &FilterChange) -> String {
    change
        .select_state
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn apply_other(others: &mut [(&'static str, String)], change: &FilterChange) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Some(slot) = usize::try_from(child.position)
        .ok()
        .and_then(|position| others.get_mut(position))
    else {
        return;
    };
    if let Some(value) = &child.text_state {
        slot.1.clone_from(value);
    }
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
    fn filter_list_keeps_the_original_shape() {
        let filters = filter_list();
        assert_eq!(filters.len(), 4);
        match filters.get(1).unwrap() {
            Filter::Select { name, values, .. } => {
                assert_eq!(name, "Genre");
                assert_eq!(values.len(), 85);
                assert_eq!(values.first().map(String::as_str), Some("All"));
                assert_eq!(values.last().map(String::as_str), Some("Zombies"));
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("expected a select"),
        }
    }

    #[test]
    fn search_params_follow_the_filter_positions() {
        let params = search_params(&[
            select_change(STATUS_POSITION, 1),
            select_change(GENRE_POSITION, 2),
        ]);
        assert_eq!(params.status, "ongoing");
        assert_eq!(params.genre, "action");
        assert_eq!(params.others.first().unwrap().0, "rating_min");
        assert_eq!(params.others.first().unwrap().1, "");
    }

    #[test]
    fn blank_selections_stay_empty() {
        let params = search_params(&[]);
        assert_eq!(params.status, "");
        assert_eq!(params.genre, "");
    }
}
