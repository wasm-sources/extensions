use ext_common::api::Filter;

use crate::sites::Quirk;

pub(crate) const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Latest", "latest"),
    ("Popular", "popular"),
    ("Newest", "newest"),
    ("Alphabetical", "alphabetical"),
];

pub(crate) const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ONGOING"),
    ("Completed", "COMPLETED"),
    ("Hiatus", "HIATUS"),
    ("Dropped", "DROPPED"),
];

pub(crate) const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
];

pub(crate) const EZMANGA_GENRES: &[(&str, &str)] = &[
    ("All", ""),
    ("Isekai", "isekai"),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("All Ages", "all-ages"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("GORE", "gore"),
    ("Game World", "game-world"),
    ("Gender Bender", "gender-bender"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Josei", "josei"),
    ("Magic", "magic"),
    ("Martial Arts", "martial-arts"),
    ("Modern", "modern"),
    ("Mystery", "mystery"),
    ("Psychological", "psychological"),
    ("Regression", "regression"),
    ("Romance", "romance"),
    ("Royalty", "royalty"),
    ("School Life", "school-life"),
    ("Science Fiction", "science-fiction"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Thriller", "thriller"),
    ("Webtoon", "webtoon"),
    ("Another World", "another-world"),
    ("Crossdressing", "crossdressing"),
    ("Dr", "dr"),
    ("Elf", "elf"),
    ("Female Cartoon", "emale-cartoon"),
    ("Full Color", "full-color"),
    ("Love Affair", "love-affair"),
    ("Manhwa", "manhwa"),
    ("Pure", "pure"),
    ("Revenge", "revenge"),
    ("Shoujo", "shoujo"),
    ("White Cat", "white-cat"),
];

pub(crate) const QISCANS_GENRES: &[(&str, &str)] = &[
    ("All", ""),
    ("Acting", "acting"),
    ("Action", "action"),
    ("Action (Alt)", "action-582"),
    ("Adventure", "adventure"),
    ("Adventure (Alt)", "adventure-589"),
    ("Apocalypse", "apocalypce"),
    ("Comedy", "comedy"),
    ("Cooking", "cooking"),
    ("Crazy MC", "crazy-mc"),
    ("Cultivation", "cultivation"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Fantasy (Alt)", "fantasy-747"),
    ("Fight", "fight"),
    ("Gender Bender", "gender-bender"),
    ("Harem", "harem"),
    ("Hidden", "hidden"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Josei", "josei"),
    ("Live", "live"),
    ("Magic", "magic"),
    ("Manhua", "manhua"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Medieval Area", "medieval-area"),
    ("Munchkin", "munchkin"),
    ("Murim", "murim"),
    ("Mystery", "mystery"),
    ("Myth", "myth"),
    ("Politics", "politics"),
    ("Psychological", "psychological"),
    ("Reincarnation", "reincarnation"),
    ("Revenge", "revenge"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Superpower", "superpower"),
    ("System", "system"),
    ("Taming", "taming"),
    ("Tower", "tower"),
    ("Tragedy", "tragedy"),
    ("Urban", "urban"),
    ("Vampires", "vampiers"),
    ("Virtual Reality", "virtual-reality"),
    ("Wuxia", "wuxia"),
];

#[must_use]
pub(crate) fn genre_entries(quirks: &[Quirk]) -> Option<&'static [(&'static str, &'static str)]> {
    if quirks.contains(&Quirk::EzmangaGenres) {
        Some(EZMANGA_GENRES)
    } else if quirks.contains(&Quirk::QiscansGenres) {
        Some(QISCANS_GENRES)
    } else {
        None
    }
}

fn select_filter(name: &str, entries: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: entries
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn build_filters(quirks: &[Quirk]) -> Vec<Filter> {
    let mut list = vec![
        select_filter("Sort", SORT_OPTIONS),
        select_filter("Status", STATUS_OPTIONS),
        select_filter("Type", TYPE_OPTIONS),
    ];
    if let Some(genres) = genre_entries(quirks) {
        list.push(select_filter("Genre", genres));
    }
    list
}
