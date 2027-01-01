use ext_common::api::{Filter, FilterChange};

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("كل الأنواع", ""),
    ("مانجا", "manga"),
    ("مانهوا", "manhwa"),
    ("كوميك", "comic"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("كل الحالات", ""),
    ("مستمرّة", "ongoing"),
    ("مكتملة", "completed"),
    ("متوقّفة مؤقتاً", "hiatus"),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("الأحدث", "latest"),
    ("الأكثر مشاهدةً", "popular"),
    ("الأكثر إعجاباً", "most_liked"),
    ("أ–ي", "alpha"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("كل التصنيفات", ""),
    ("Action", "action"),
    ("Adult Cast", "adult-cast"),
    ("Adventure", "adventure"),
    ("Avant Garde", "avant-garde"),
    ("Award Winning", "award-winning"),
    ("Boys Love", "boys-love"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Erotica", "erotica"),
    ("Fantasy", "fantasy"),
    ("Gag Humor", "gag-humor"),
    ("Girls Love", "girls-love"),
    ("Gore", "gore"),
    ("Gourmet", "gourmet"),
    ("Harem", "harem"),
    ("هنتاي", "hentai"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Kids", "kids"),
    ("Mahou Shoujo", "mahou-shoujo"),
    ("Martial Arts", "martial-arts"),
    ("Mecha", "mecha"),
    ("Military", "military"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Mythology", "mythology"),
    ("Parody", "parody"),
    ("Psychological", "psychological"),
    ("Racing", "racing"),
    ("Reincarnation", "reincarnation"),
    ("Romance", "romance"),
    ("Samurai", "samurai"),
    ("School", "school"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Space", "space"),
    ("Sports", "sports"),
    ("Strategy Game", "strategy-game"),
    ("Super Power", "super-power"),
    ("Supernatural", "supernatural"),
    ("Suspense", "suspense"),
    ("Time Travel", "time-travel"),
    ("Vampire", "vampire"),
    ("Villainess", "villainess"),
    ("Visual Arts", "visual-arts"),
    ("Workplace", "workplace"),
];

pub(crate) const LATEST_SORT: &str = "latest";

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("النوع", TYPE_OPTIONS),
        select("الحالة", STATUS_OPTIONS),
        select("التصنيفات", GENRE_OPTIONS),
        Filter::Select {
            name: "الترتيب".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: i32::try_from(
                SORT_OPTIONS
                    .iter()
                    .position(|(_, value)| *value == LATEST_SORT)
                    .unwrap_or(0),
            )
            .unwrap_or(0),
        },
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

pub(crate) struct FilterState {
    kind: String,
    status: String,
    genre: String,
    sort: String,
}

impl FilterState {
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            kind: String::new(),
            status: String::new(),
            genre: String::new(),
            sort: LATEST_SORT.to_owned(),
        };
        for change in changes {
            let Some(value) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
            else {
                continue;
            };
            match change.position {
                0 => state.kind.clone_from(&option(TYPE_OPTIONS, value)),
                1 => state.status.clone_from(&option(STATUS_OPTIONS, value)),
                2 => state.genre.clone_from(&option(GENRE_OPTIONS, value)),
                3 => state.sort = option(SORT_OPTIONS, value),
                _ => {}
            }
        }
        state
    }

    pub(crate) fn query_pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = vec![("sort", self.sort.clone())];
        if !self.kind.is_empty() {
            pairs.push(("type", self.kind.clone()));
        }
        if !self.status.is_empty() {
            pairs.push(("status", self.status.clone()));
        }
        if !self.genre.is_empty() {
            pairs.push(("genre", self.genre.clone()));
        }
        pairs
    }
}

fn option(options: &[(&str, &str)], state: usize) -> String {
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_state_sorts_by_latest() {
        assert_eq!(
            FilterState::from_changes(&[]).query_pairs(),
            vec![("sort", "latest".to_owned())]
        );
    }

    #[test]
    fn the_type_and_sort_selects_add_their_parameters() {
        let changes = [
            FilterChange {
                position: 0,
                select_state: Some(3),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                select_state: Some(1),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            FilterState::from_changes(&changes).query_pairs(),
            vec![("sort", "popular".to_owned()), ("type", "comic".to_owned()),]
        );
    }

    #[test]
    fn the_filter_list_matches_the_recorded_options() {
        let filters = filter_list();
        assert_eq!(filters.len(), 4);
        match filters.get(3).unwrap() {
            Filter::Select {
                values, default, ..
            } => {
                assert_eq!(values.len(), 4);
                assert_eq!(*default, 0);
            }
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
    }
}
