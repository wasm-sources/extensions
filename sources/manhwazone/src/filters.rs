use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: [(&str, &str); 7] = [
    ("Popularity", "popularity"),
    ("Latest", "latest"),
    ("Rank", "rank"),
    ("Score", "score"),
    ("Follower", "follower"),
    ("A → Z", "name_asc"),
    ("Z → A", "name_desc"),
];

pub(crate) const STATUSES: [(&str, &str); 5] = [
    ("All Status", ""),
    ("Finished", "finished"),
    ("On Hiatus", "on_hiatus"),
    ("On Going", "currently_publishing"),
    ("Discontinued", "discontinued"),
];

pub(crate) const GENRES: [(&str, &str); 79] = [
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Avant Garde", "avant-garde"),
    ("Award Winning", "award-winning"),
    ("Boys Love", "boys-love"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Girls Love", "girls-love"),
    ("Gourmet", "gourmet"),
    ("Horror", "horror"),
    ("Mystery", "mystery"),
    ("Romance", "romance"),
    ("Sci-Fi", "sci-fi"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Suspense", "suspense"),
    ("Urban Fantasy", "urban-fantasy"),
    ("Ecchi", "ecchi"),
    ("Erotica", "erotica"),
    ("Hentai", "hentai"),
    ("Adult Cast", "adult-cast"),
    ("Anthropomorphic", "anthropomorphic"),
    ("CGDCT", "cgdct"),
    ("Childcare", "childcare"),
    ("Combat Sports", "combat-sports"),
    ("Crossdressing", "crossdressing"),
    ("Delinquents", "delinquents"),
    ("Detective", "detective"),
    ("Educational", "educational"),
    ("Gag Humor", "gag-humor"),
    ("Gore", "gore"),
    ("Harem", "harem"),
    ("High Stakes Game", "high-stakes-game"),
    ("Historical", "historical"),
    ("Idols (Female)", "idols-female"),
    ("Idols (Male)", "idols-male"),
    ("Isekai", "isekai"),
    ("Iyashikei", "iyashikei"),
    ("Love Polygon", "love-polygon"),
    ("Magical Sex Shift", "magical-sex-shift"),
    ("Mahou Shoujo", "mahou-shoujo"),
    ("Martial Arts", "martial-arts"),
    ("Mecha", "mecha"),
    ("Medical", "medical"),
    ("Memoir", "memoir"),
    ("Military", "military"),
    ("Music", "music"),
    ("Mythology", "mythology"),
    ("Organized Crime", "organized-crime"),
    ("Otaku Culture", "otaku-culture"),
    ("Parody", "parody"),
    ("Performing Arts", "performing-arts"),
    ("Pets", "pets"),
    ("Psychological", "psychological"),
    ("Racing", "racing"),
    ("Reincarnation", "reincarnation"),
    ("Reverse Harem", "reverse-harem"),
    ("Romantic Subtext", "romantic-subtext"),
    ("Samurai", "samurai"),
    ("School", "school"),
    ("Showbiz", "showbiz"),
    ("Space", "space"),
    ("Strategy Game", "strategy-game"),
    ("Super Power", "super-power"),
    ("Survival", "survival"),
    ("Team Sports", "team-sports"),
    ("Time Travel", "time-travel"),
    ("Vampire", "vampire"),
    ("Video Game", "video-game"),
    ("Villainess", "villainess"),
    ("Visual Arts", "visual-arts"),
    ("Workplace", "workplace"),
    ("Josei", "josei"),
    ("Kids", "kids"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
];

pub(crate) const SORT_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;
pub(crate) const GENRE_POSITION: i32 = 2;

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sort By".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

pub(crate) fn select_state(
    changes: &[FilterChange],
    position: i32,
    values: &[(&str, &str)],
) -> usize {
    let index = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    usize::try_from(index)
        .ok()
        .filter(|index| *index < values.len())
        .unwrap_or(0)
}

pub(crate) fn checked_genres(changes: &[FilterChange]) -> Vec<&'static str> {
    changes
        .iter()
        .filter(|change| change.position == GENRE_POSITION)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|child| child.check_box_state == Some(true))
        .filter_map(|child| usize::try_from(child.position).ok())
        .filter_map(|index| GENRES.get(index).map(|(_, slug)| *slug))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, index: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(index),
            ..FilterChange::default()
        }
    }

    fn genre(position: i32, checked: bool) -> FilterChange {
        FilterChange {
            position: GENRE_POSITION,
            group_change: Some(Box::new(FilterChange {
                position,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn select_states_fall_back_to_the_first_entry() {
        assert_eq!(select_state(&[], SORT_POSITION, &SORTS), 0);
        assert_eq!(
            select_state(&[select(SORT_POSITION, 3)], SORT_POSITION, &SORTS),
            3
        );
        assert_eq!(
            select_state(&[select(SORT_POSITION, 99)], SORT_POSITION, &SORTS),
            0
        );
        assert_eq!(
            select_state(&[select(STATUS_POSITION, 2)], SORT_POSITION, &SORTS),
            0
        );
    }

    #[test]
    fn only_checked_genres_are_kept() {
        assert_eq!(
            checked_genres(&[genre(0, true), genre(1, false), genre(2, true)]),
            vec!["action", "avant-garde"]
        );
        assert_eq!(checked_genres(&[genre(0, false)]), Vec::<&str>::new());
    }

    #[test]
    fn the_filter_list_names_every_genre_once() {
        let genres = filter_list().pop();
        assert!(
            matches!(genres, Some(Filter::Group { filters, .. }) if filters.len() == GENRES.len())
        );
    }
}
