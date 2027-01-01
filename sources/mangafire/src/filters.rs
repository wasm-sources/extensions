use ext_common::api::{Filter, FilterChange, TriState};

pub(crate) const RATINGS: &[(&str, &str)] = &[
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
    ("Pornographic", "pornographic"),
];

const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Other", "other"),
];

const GENRES: &[(&str, &str)] = &[
    ("Action", "1"),
    ("Adult", "268929"),
    ("Adventure", "78"),
    ("Avant Garde", "3"),
    ("Boys Love", "4"),
    ("Comedy", "5"),
    ("Crime", "268921"),
    ("Demons", "77"),
    ("Drama", "6"),
    ("Ecchi", "7"),
    ("Fantasy", "79"),
    ("Girls Love", "9"),
    ("Gourmet", "10"),
    ("Harem", "11"),
    ("Hentai", "268930"),
    ("Historical", "268922"),
    ("Horror", "530"),
    ("Isekai", "13"),
    ("Iyashikei", "531"),
    ("Josei", "15"),
    ("Kids", "532"),
    ("Magic", "539"),
    ("Magical Girls", "268923"),
    ("Mahou Shoujo", "533"),
    ("Martial Arts", "534"),
    ("Mature", "268931"),
    ("Mecha", "19"),
    ("Medical", "268924"),
    ("Military", "535"),
    ("Music", "21"),
    ("Mystery", "22"),
    ("Parody", "23"),
    ("Philosophical", "268925"),
    ("Psychological", "536"),
    ("Reverse Harem", "25"),
    ("Romance", "26"),
    ("School", "73"),
    ("Sci-Fi", "28"),
    ("Seinen", "537"),
    ("Shoujo", "30"),
    ("Shounen", "31"),
    ("Slice of Life", "538"),
    ("Smut", "268932"),
    ("Space", "33"),
    ("Sports", "34"),
    ("Super Power", "75"),
    ("Superhero", "268926"),
    ("Supernatural", "76"),
    ("Suspense", "37"),
    ("Thriller", "38"),
    ("Tragedy", "268927"),
    ("Vampire", "39"),
    ("Wuxia", "268928"),
];

const THEMES: &[(&str, &str)] = &[
    ("Aliens", "268933"),
    ("Animals", "268934"),
    ("Cooking", "268935"),
    ("Crossdressing", "268936"),
    ("Delinquents", "268937"),
    ("Demons", "268938"),
    ("Genderswap", "268939"),
    ("Ghosts", "268940"),
    ("Gyaru", "268941"),
    ("Harem", "268942"),
    ("Incest", "268943"),
    ("Loli", "268944"),
    ("Mafia", "268945"),
    ("Magic", "268946"),
    ("Martial Arts", "268947"),
    ("Military", "268948"),
    ("Monster Girls", "268949"),
    ("Monsters", "268950"),
    ("Music", "268951"),
    ("Ninja", "268952"),
    ("Office Workers", "268953"),
    ("Police", "268954"),
    ("Post-Apocalyptic", "268955"),
    ("Reincarnation", "268956"),
    ("Reverse Harem", "268957"),
    ("Samurai", "268958"),
    ("School Life", "268959"),
    ("Shota", "268960"),
    ("Supernatural", "268961"),
    ("Survival", "268962"),
    ("Time Travel", "268963"),
    ("Traditional Games", "268964"),
    ("Vampires", "268965"),
    ("Video Games", "268966"),
    ("Villainess", "268967"),
    ("Virtual Reality", "268968"),
    ("Zombies", "268969"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Releasing", "releasing"),
    ("Finished", "finished"),
    ("On Hiatus", "on_hiatus"),
    ("Discontinued", "discontinued"),
    ("Not Yet Released", "not_yet_released"),
];

const SORTS: &[(&str, &str, &str); 12] = &[
    ("Latest update", "order[chapter_updated_at]", "desc"),
    ("Best match", "order[relevance]", "desc"),
    ("Recently added", "order[created_at]", "desc"),
    ("Title (A–Z)", "order[title]", "asc"),
    ("Title (Z–A)", "order[title]", "desc"),
    ("Year (newest)", "order[year]", "desc"),
    ("Year (oldest)", "order[year]", "asc"),
    ("Highest rated", "order[score]", "desc"),
    ("Most viewed · 7 days", "order[views_7d]", "desc"),
    ("Most viewed · 30 days", "order[views_30d]", "desc"),
    ("Most viewed · all time", "order[views_total]", "desc"),
    ("Most followed", "order[follows_total]", "desc"),
];

fn checks(name: &str, options: &[(&str, &str)], enabled: &[String]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, val)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: enabled.iter().any(|item| item == val),
            })
            .collect(),
    }
}

pub(crate) fn list(ratings: &[String]) -> Vec<Filter> {
    let separator = || Filter::Separator {
        name: String::new(),
    };
    let text = |name: &str| Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    };
    vec![
        checks("Content Rating", RATINGS, ratings),
        separator(),
        checks("Type", TYPES, &[]),
        separator(),
        Filter::Select {
            name: "Genre and theme match mode".to_owned(),
            values: vec!["AND".to_owned(), "OR".to_owned()],
            default: 0,
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::TriState {
                    name: (*label).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        separator(),
        checks("Themes", THEMES, &[]),
        separator(),
        checks("Status", STATUSES, &[]),
        separator(),
        text("Author / Artist"),
        text("Release year (From)"),
        text("Release year (To)"),
        text("Minimum chapters"),
        separator(),
        Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS
                .iter()
                .map(|(name, _, _)| (*name).to_owned())
                .collect(),
            default: 1,
        },
    ]
}

pub(crate) fn rating_pairs(
    ratings: &[String],
) -> impl Iterator<Item = (&'static str, String)> + '_ {
    RATINGS
        .iter()
        .filter(|(_, value)| ratings.iter().any(|rating| rating == value))
        .map(|(_, value)| ("content_rating[]", (*value).to_owned()))
}

fn latest_change(changes: &[FilterChange], position: i32) -> impl Iterator<Item = &FilterChange> {
    changes.iter().rev().filter(move |c| c.position == position)
}

fn child_changes(
    changes: &[FilterChange],
    position: i32,
    index: usize,
) -> impl Iterator<Item = &FilterChange> {
    latest_change(changes, position)
        .filter_map(|change| change.group_change.as_deref())
        .filter(move |change| usize::try_from(change.position) == Ok(index))
}

pub(crate) fn text_state(changes: &[FilterChange], position: i32) -> &str {
    latest_change(changes, position)
        .find_map(|c| c.text_state.as_deref())
        .unwrap_or_default()
}

fn check_pairs(
    pairs: &mut Vec<(&'static str, String)>,
    changes: &[FilterChange],
    position: i32,
    key: &'static str,
    options: &[(&str, &str)],
    defaults: &[String],
) {
    for (index, (_, value)) in options.iter().enumerate() {
        let checked = child_changes(changes, position, index)
            .find_map(|c| c.check_box_state)
            .unwrap_or_else(|| defaults.iter().any(|rating| rating == value));
        if checked {
            pairs.push((key, (*value).to_owned()));
        }
    }
}

pub(crate) fn search_pairs(
    pairs: &mut Vec<(&'static str, String)>,
    changes: &[FilterChange],
    ratings: &[String],
) {
    check_pairs(pairs, changes, 0, "content_rating[]", RATINGS, ratings);
    check_pairs(pairs, changes, 2, "types[]", TYPES, &[]);
    let mode = if latest_change(changes, 4)
        .find_map(|c| c.select_state)
        .unwrap_or(0)
        == 0
    {
        "and"
    } else {
        "or"
    };
    pairs.extend([
        ("genres_mode", mode.to_owned()),
        ("theme_mode", mode.to_owned()),
    ]);
    for (index, (_, value)) in GENRES.iter().enumerate() {
        let key = match child_changes(changes, 5, index).find_map(|c| c.tri_state) {
            Some(TriState::Include) => "genres_in[]",
            Some(TriState::Exclude) => "genres_ex[]",
            _ => continue,
        };
        pairs.push((key, (*value).to_owned()));
    }
    check_pairs(pairs, changes, 7, "theme_ids[]", THEMES, &[]);
    check_pairs(pairs, changes, 9, "statuses[]", STATUSES, &[]);
    for (position, key) in [(12, "year_from"), (13, "year_to"), (14, "min_chap")] {
        if let Ok(value) = text_state(changes, position).parse::<i32>()
            && (position != 14 || value > 0)
        {
            pairs.push((key, value.to_string()));
        }
    }
    let index = latest_change(changes, 16)
        .find_map(|c| c.select_state)
        .unwrap_or(1);
    let (_, key, value) = usize::try_from(index)
        .ok()
        .and_then(|index| SORTS.get(index))
        .unwrap_or(&SORTS[0]);
    pairs.push((key, (*value).to_owned()));
}
