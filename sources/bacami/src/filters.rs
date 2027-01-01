use ext_common::api::{Filter, FilterChange};

#[must_use]
pub(crate) fn build() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filter diabaikan jika menggunakan pencarian teks.".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: "Genre".to_owned(),
            values: labels(GENRE),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: labels(STATUS),
            default: 0,
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: labels(TYPE),
            default: 0,
        },
        Filter::Select {
            name: "Order By".to_owned(),
            values: labels(ORDER_BY),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Centang 'Komik Baru' akan mengabaikan filter lain.".to_owned(),
        },
        Filter::CheckBox {
            name: "Komik Baru".to_owned(),
            default: false,
        },
    ]
}

fn labels(pairs: &[(&str, &str)]) -> Vec<String> {
    pairs.iter().map(|(label, _)| (*label).to_owned()).collect()
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub new_komik: bool,
    pub genre: String,
    pub status: String,
    pub kind: String,
    pub order_by: String,
}

#[must_use]
pub(crate) fn state(changes: &[FilterChange]) -> SearchState {
    SearchState {
        new_komik: checkbox_at(changes, 8).unwrap_or(false),
        genre: selected(GENRE, changes, 2),
        status: selected(STATUS, changes, 3),
        kind: selected(TYPE, changes, 4),
        order_by: selected(ORDER_BY, changes, 5),
    }
}

fn selected(pairs: &[(&str, &str)], changes: &[FilterChange], at: usize) -> String {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(at))
        .and_then(|change| change.select_state);
    let index = state
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < pairs.len())
        .unwrap_or_default();
    pairs.get(index).map_or("", |pair| pair.1).to_owned()
}

fn checkbox_at(changes: &[FilterChange], at: usize) -> Option<bool> {
    changes
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(at))
        .find_map(|change| change.check_box_state)
}

pub(crate) const ORDER_BY: &[(&str, &str)] = &[
    ("Latest Updates", "latest"),
    ("Alphabetical", "name"),
    ("Score", "score"),
];

pub(crate) const STATUS: &[(&str, &str)] = &[
    ("All", "all"),
    ("Hot", "hot"),
    ("Project", "project"),
    ("Completed", "tamat"),
];

pub(crate) const TYPE: &[(&str, &str)] = &[
    ("All", "all"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
];

pub(crate) const GENRE: &[(&str, &str)] = &[
    ("All", "all"),
    ("Action", "action-2"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Apocalypse", "apocalypse"),
    ("Comedy", "comedy"),
    (
        "Comedy Mystery Romance Slice Of Life Supernatural",
        "comedy-mystery-romance-slice-of-life-supernatural",
    ),
    (
        "Comedy Romance Slice Of Life",
        "comedy-romance-slice-of-life",
    ),
    ("Cooking", "cooking"),
    ("Crime", "crime"),
    ("Cultivation", "cultivation"),
    ("Demons", "demons"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Furry", "furry"),
    ("Game", "game"),
    ("Gender Bender", "gender-bender"),
    ("Genius", "genius"),
    ("Gore", "gore"),
    ("Harem", "harem"),
    ("Hentai", "hentai"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Lolicon", "lolicon"),
    ("Long Strip", "long-strip"),
    ("Love Polygon", "love-polygon"),
    ("Magic", "magic"),
    ("Magical Girl", "magical-girl"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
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
    ("Mystery Shounen", "mystery-shounen"),
    ("Mythology", "mythology"),
    ("One Shot", "one-shot"),
    ("Oneshot", "oneshot"),
    ("Parody", "parody"),
    ("Philosophical", "philosophical"),
    ("Police", "police"),
    ("Post-Apocalyptic", "post-apocalyptic"),
    ("Psychological", "psychological"),
    ("Rebirth", "rebirth"),
    ("Reincarnation", "reincarnation"),
    ("Romance", "romance"),
    ("Romantic Subtext", "romantic-subtext"),
    ("Samurai", "samurai"),
    ("School", "school"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shotacon", "shotacon"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Space", "space"),
    ("Sports", "sports"),
    ("Superhero", "superhero"),
    ("Supernatural", "supernatural"),
    ("Super Power", "super-power"),
    ("Survival", "survival"),
    ("Suspense", "suspense"),
    ("System", "system"),
    ("Team Sports", "team-sports"),
    ("Thriller", "thriller"),
    ("Time Travel", "time-travel"),
    ("Tragedy", "tragedy"),
    ("Urban", "urban"),
    ("Urban Fantasy", "urban-fantasy"),
    ("Vampire", "vampire"),
    ("Video Game", "video-game"),
    ("Villainess", "villainess"),
    ("Visual Arts", "visual-arts"),
    ("Webtoon", "webtoon"),
    ("Webtoons", "webtoons"),
    ("Wuxia", "wuxia"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
    ("Zombies", "zombies"),
];
