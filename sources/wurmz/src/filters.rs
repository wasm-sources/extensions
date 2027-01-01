use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Update Terbaru", "update"),
    ("Komik Baru", "new"),
    ("Terlama", "old"),
    ("Populer Hari Ini", "popular_today"),
    ("Populer 3 Hari", "popular_3d"),
    ("Populer 7 Hari", "popular_7d"),
    ("Populer 1 Bulan", "popular_30d"),
    ("Populer Sepanjang Masa", "popular_all"),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Semua Tipe", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Semua Status", ""),
    ("Ongoing", "ongoing"),
    ("Tamat", "tamat"),
    ("Hiatus", "hiatus"),
    ("Drop", "drop"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Semua Genre", ""),
    ("18+", "18+"),
    ("4-Koma", "4-Koma"),
    ("Action", "Action"),
    ("Adaptation", "Adaptation"),
    ("Adventure", "Adventure"),
    ("Age Gap", "Age Gap"),
    ("Aliens", "Aliens"),
    ("Animals", "Animals"),
    ("Anthology", "Anthology"),
    ("BDSM", "BDSM"),
    ("Beasts", "Beasts"),
    ("Bloody", "Bloody"),
    ("Bodyswap", "Bodyswap"),
    ("Boys", "Boys"),
    ("Cheating", "Cheating"),
    ("Childhood Friends", "Childhood Friends"),
    ("College Life", "College Life"),
    ("Comedy", "Comedy"),
    ("Cooking", "Cooking"),
    ("Crime", "Crime"),
    ("Crossdressing", "Crossdressing"),
    ("Cunnilingus", "Cunnilingus"),
    ("Delinguents", "Delinguents"),
    ("Dementia", "Dementia"),
    ("Demons", "Demons"),
    ("Doujinshi", "Doujinshi"),
    ("Drama", "Drama"),
    ("Dungeons", "Dungeons"),
    ("Ecchi", "Ecchi"),
    ("Fantasy", "Fantasy"),
    ("Femdom", "Femdom"),
    ("Fetish", "Fetish"),
    ("Game", "Game"),
    ("Gender Bender", "Gender Bender"),
    ("Ghosts", "Ghosts"),
    ("Girls", "Girls"),
    ("Gore", "Gore"),
    ("Guideverse", "Guideverse"),
    ("Gyaru", "Gyaru"),
    ("Harem", "Harem"),
    ("Hentai", "Hentai"),
    ("Historical", "Historical"),
    ("Horror", "Horror"),
    ("Incest", "Incest"),
    ("Infidelity", "Infidelity"),
    ("Isekai", "Isekai"),
    ("Josei", "Josei"),
    ("Kids", "Kids"),
    ("Lolicon", "Lolicon"),
    ("Mafia", "Mafia"),
    ("Magic", "Magic"),
    ("Martial Art", "Martial Art"),
    ("Mature", "Mature"),
    ("Mecha", "Mecha"),
    ("Medical", "Medical"),
    ("Milf", "Milf"),
    ("Military", "Military"),
    ("Monsters", "Monsters"),
    ("Music", "Music"),
    ("Mystery", "Mystery"),
    ("NTR", "NTR"),
    ("Nakadashi", "Nakadashi"),
    ("Ninja", "Ninja"),
    ("Non-human", "Non-human"),
    ("Office Workers", "Office Workers"),
    ("Omegaverse", "Omegaverse"),
    ("One Shot", "One Shot"),
    ("Parodi", "Parodi"),
    ("Philosophical", "Philosophical"),
    ("Police", "Police"),
    ("Post-Apocalyptic", "Post-Apocalyptic"),
    ("Project", "Project"),
    ("Psychological", "Psychological"),
    ("Regression", "Regression"),
    ("Reincarnation", "Reincarnation"),
    ("Revenge", "Revenge"),
    ("Reverse Harem", "Reverse Harem"),
    ("Reverse Isekai", "Reverse Isekai"),
    ("Romance", "Romance"),
    ("Royal Family", "Royal Family"),
    ("Royalty", "Royalty"),
    ("Samurai", "Samurai"),
    ("School", "School"),
    ("Sci-fi", "Sci-fi"),
    ("Seinen", "Seinen"),
    ("Shotacon", "Shotacon"),
    ("Shoujo", "Shoujo"),
    ("Shoujo Ai", "Shoujo Ai"),
    ("Shounen", "Shounen"),
    ("Shounen Ai", "Shounen Ai"),
    ("Showbiz", "Showbiz"),
    ("Slice of Life", "Slice of Life"),
    ("Sport", "Sport"),
    ("Super Power", "Super Power"),
    ("Supernatural", "Supernatural"),
    ("Survival", "Survival"),
    ("System", "System"),
    ("Thriller", "Thriller"),
    ("Time Travel", "Time Travel"),
    ("Tragedy", "Tragedy"),
    ("Transmigration", "Transmigration"),
    ("Vampire", "Vampire"),
    ("Villain", "Villain"),
    ("Villainess", "Villainess"),
    ("Violence", "Violence"),
    ("Virtual Reality", "Virtual Reality"),
    ("Webtoons", "Webtoons"),
    ("Yakuzas", "Yakuzas"),
    ("Yaoi", "Yaoi"),
    ("Yuri", "Yuri"),
    ("Zombies", "Zombies"),
];

pub(crate) const SORT_POSITION: usize = 0;
pub(crate) const TYPE_POSITION: usize = 1;
pub(crate) const STATUS_POSITION: usize = 2;
pub(crate) const GENRE_POSITION: usize = 3;

fn select(name: &str, table: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Urutkan", SORTS),
        select("Tipe", TYPES),
        select("Status", STATUSES),
        select("Genre", GENRES),
    ]
}

#[must_use]
pub(crate) fn selected<'a>(
    changes: &[FilterChange],
    position: usize,
    table: &'a [(&str, &'a str)],
) -> Option<&'a str> {
    changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| table.get(index))
        .map(|(_, value)| *value)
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
    fn the_default_sort_is_update() {
        assert_eq!(selected(&[], SORT_POSITION, SORTS), None);
        assert_eq!(
            selected(&[change(0, 0)], SORT_POSITION, SORTS),
            Some("update")
        );
        assert_eq!(
            selected(&[change(0, 7)], SORT_POSITION, SORTS),
            Some("popular_all")
        );
        assert_eq!(selected(&[change(0, 9)], SORT_POSITION, SORTS), None);
    }

    #[test]
    fn empty_options_are_preserved_so_callers_can_skip_them() {
        assert_eq!(selected(&[change(1, 0)], TYPE_POSITION, TYPES), Some(""));
        assert_eq!(
            selected(&[change(2, 2)], STATUS_POSITION, STATUSES),
            Some("tamat")
        );
        assert_eq!(
            selected(&[change(3, 1)], GENRE_POSITION, GENRES),
            Some("18+")
        );
    }

    #[test]
    fn the_filter_list_has_four_selects() {
        let list = filters();
        assert_eq!(list.len(), 4);
        assert!(
            matches!(list.get(3).unwrap(), Filter::Select { name, values, .. } if name == "Genre" && values.len() == GENRES.len())
        );
    }
}
