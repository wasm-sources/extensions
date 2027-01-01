use ext_common::api::{Filter, FilterChange, TriState};

const RATINGS: &[(&str, &str); 4] = &[
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
    ("Pornographic", "pornographic"),
];

pub(crate) const RATING_OPTIONS: &[(&str, &str); 5] = &[
    ("Default (Suggestive)", ""),
    ("Up to Safe", "safe"),
    ("Up to Suggestive", "suggestive"),
    ("Up to Erotica", "erotica"),
    ("Up to Pornographic", "pornographic"),
];

const SORTS: &[(&str, &str)] = &[
    ("Default", ""),
    ("Popular", "popular"),
    ("Best match", "relevance"),
    ("Recently updated", "updated"),
    ("Newest releases", "year_newest"),
    ("Oldest releases", "year_oldest"),
    ("Title A to Z", "title"),
];

const KINDS: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("On hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
];

const LANGUAGES: &[(&str, &str)] = &[
    ("Japanese", "ja"),
    ("Korean", "ko"),
    ("Chinese", "zh"),
    ("Chinese (Hong Kong)", "zh-hk"),
];

const MATCH: &[(&str, &str)] = &[("All", ""), ("Any", "any")];

pub(crate) const GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Boys' Love",
    "Comedy",
    "Crime",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Girls' Love",
    "Gore",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Magical Girls",
    "Mature",
    "Mecha",
    "Medical",
    "Mystery",
    "Philosophical",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Seinen",
    "Sexual Violence",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Sports",
    "Superhero",
    "Thriller",
    "Tragedy",
    "Wuxia",
    "Yaoi",
    "Yuri",
];

pub(crate) const FORMATS: &[&str] = &[
    "4-Koma",
    "Adaptation",
    "Anthology",
    "Award Winning",
    "Doujinshi",
    "Fan Colored",
    "Full Color",
    "Long Strip",
    "Official Colored",
    "Oneshot",
    "Self-Published",
    "User Created",
    "Web Comic",
];

pub(crate) const THEMES: &[&str] = &[
    "Aliens",
    "Animals",
    "Cooking",
    "Crossdressing",
    "Delinquents",
    "Demons",
    "Genderswap",
    "Ghosts",
    "Gyaru",
    "Harem",
    "Incest",
    "Loli",
    "Mafia",
    "Magic",
    "Martial Arts",
    "Military",
    "Monster Girls",
    "Monsters",
    "Music",
    "Ninja",
    "Office Workers",
    "Police",
    "Post-Apocalyptic",
    "Reincarnation",
    "Reverse Harem",
    "Samurai",
    "School Life",
    "Shota",
    "Supernatural",
    "Survival",
    "Time Travel",
    "Traditional Games",
    "Vampires",
    "Video Games",
    "Villainess",
    "Virtual Reality",
    "Zombies",
];

fn select(name: &str, options: &[(&str, &str)], default: &str) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(
            options
                .iter()
                .position(|(_, value)| *value == default)
                .unwrap_or(0),
        )
        .unwrap_or_default(),
    }
}

fn rating_defaults(up_to: &str) -> Vec<bool> {
    let last = RATINGS
        .iter()
        .position(|(_, value)| *value == up_to)
        .map_or(0, |index| index + 1);
    (0..RATINGS.len()).map(|index| index < last).collect()
}

fn rating_group(up_to: &str) -> Filter {
    let defaults = rating_defaults(up_to);
    Filter::Group {
        name: "Content rating".to_owned(),
        filters: RATINGS
            .iter()
            .zip(defaults)
            .map(|((label, _), default)| Filter::CheckBox {
                name: (*label).to_owned(),
                default,
            })
            .collect(),
    }
}

fn check_box_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn tri_state_group(name: &str, options: &[&str]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|label| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

fn text(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

#[must_use]
pub(crate) fn filter_list(rating: &str) -> Vec<Filter> {
    vec![
        select("Sort", SORTS, ""),
        check_box_group("Type", KINDS),
        check_box_group("Status", STATUSES),
        check_box_group("Demographic", DEMOGRAPHICS),
        check_box_group("Original language", LANGUAGES),
        rating_group(rating),
        text("Minimum chapters"),
        select("Genres and tags must match", MATCH, ""),
        tri_state_group("Genres", GENRES),
        tri_state_group("Formats", FORMATS),
        tri_state_group("Themes", THEMES),
        text("Tags (comma-separated, -tag to exclude)"),
        text("Year from"),
        text("Year to"),
        text("Author"),
        text("Artist"),
        text("Studio"),
    ]
}

pub(crate) struct SearchState {
    pub sort: String,
    pub kinds: Vec<bool>,
    pub statuses: Vec<bool>,
    pub demographics: Vec<bool>,
    pub languages: Vec<bool>,
    pub ratings: Vec<bool>,
    pub chapters: String,
    pub matching: String,
    pub genres: Vec<TriState>,
    pub formats: Vec<TriState>,
    pub themes: Vec<TriState>,
    pub tags: String,
    pub year_from: String,
    pub year_to: String,
    pub author: String,
    pub artist: String,
    pub studio: String,
}

impl SearchState {
    #[must_use]
    pub(crate) fn new(rating: &str) -> Self {
        Self {
            sort: String::new(),
            kinds: vec![false; KINDS.len()],
            statuses: vec![false; STATUSES.len()],
            demographics: vec![false; DEMOGRAPHICS.len()],
            languages: vec![false; LANGUAGES.len()],
            ratings: rating_defaults(rating),
            chapters: String::new(),
            matching: String::new(),
            genres: vec![TriState::Ignore; GENRES.len()],
            formats: vec![TriState::Ignore; FORMATS.len()],
            themes: vec![TriState::Ignore; THEMES.len()],
            tags: String::new(),
            year_from: String::new(),
            year_to: String::new(),
            author: String::new(),
            artist: String::new(),
            studio: String::new(),
        }
    }

    pub(crate) fn apply(&mut self, change: &FilterChange) {
        let Ok(position) = usize::try_from(change.position) else {
            return;
        };
        match position {
            0 => self.sort = select_value(SORTS, change),
            1 => apply_checks(&mut self.kinds, change, KINDS),
            2 => apply_checks(&mut self.statuses, change, STATUSES),
            3 => apply_checks(&mut self.demographics, change, DEMOGRAPHICS),
            4 => apply_checks(&mut self.languages, change, LANGUAGES),
            5 => apply_checks(&mut self.ratings, change, RATINGS),
            6 => {
                if let Some(text) = &change.text_state {
                    self.chapters.clone_from(text);
                }
            }
            7 => self.matching = select_value(MATCH, change),
            8 => apply_tri_states(&mut self.genres, change),
            9 => apply_tri_states(&mut self.formats, change),
            10 => apply_tri_states(&mut self.themes, change),
            11 => {
                if let Some(text) = &change.text_state {
                    self.tags.clone_from(text);
                }
            }
            12 => {
                if let Some(text) = &change.text_state {
                    self.year_from.clone_from(text);
                }
            }
            13 => {
                if let Some(text) = &change.text_state {
                    self.year_to.clone_from(text);
                }
            }
            14 => {
                if let Some(text) = &change.text_state {
                    self.author.clone_from(text);
                }
            }
            15 => {
                if let Some(text) = &change.text_state {
                    self.artist.clone_from(text);
                }
            }
            16 => {
                if let Some(text) = &change.text_state {
                    self.studio.clone_from(text);
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn params(&self) -> Vec<(String, String)> {
        let mut params = Vec::new();
        add_value(&mut params, "sort", &self.sort);
        add_checks(&mut params, "kind", &self.kinds, KINDS);
        add_checks(&mut params, "status", &self.statuses, STATUSES);
        add_checks(&mut params, "demographic", &self.demographics, DEMOGRAPHICS);
        add_checks(&mut params, "language", &self.languages, LANGUAGES);
        add_checks(&mut params, "rated", &self.ratings, RATINGS);
        let chapters_trimmed = self.chapters.trim();
        if chapters_trimmed.parse::<i32>().is_ok() {
            add_value(&mut params, "chapters", chapters_trimmed);
        }
        add_value(&mut params, "match", &self.matching);
        add_tri_states(&mut params, "genre", "xgenre", &self.genres, GENRES);
        add_tri_states(&mut params, "tag", "xtag", &self.formats, FORMATS);
        add_tri_states(&mut params, "tag", "xtag", &self.themes, THEMES);
        for tag in self
            .tags
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
        {
            match tag.strip_prefix('-') {
                Some(excluded) => {
                    let name = excluded.trim();
                    if !name.is_empty() {
                        params.push(("xtag".to_owned(), name.to_owned()));
                    }
                }
                None => params.push(("tag".to_owned(), tag.to_owned())),
            }
        }
        add_number(&mut params, "from", &self.year_from);
        add_number(&mut params, "to", &self.year_to);
        add_text(&mut params, "author", &self.author);
        add_text(&mut params, "artist", &self.artist);
        add_text(&mut params, "studio", &self.studio);
        params
    }
}

fn select_value(options: &[(&str, &str)], change: &FilterChange) -> String {
    change
        .select_state
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| options.get(index))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn apply_checks(target: &mut [bool], change: &FilterChange, options: &[(&str, &str)]) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Ok(position) = usize::try_from(child.position) else {
        return;
    };
    if position >= options.len() {
        return;
    }
    if let Some(value) = child.check_box_state
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn apply_tri_states(target: &mut [TriState], change: &FilterChange) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Ok(position) = usize::try_from(child.position) else {
        return;
    };
    if position >= target.len() {
        return;
    }
    if let Some(state) = child.tri_state
        && let Some(slot) = target.get_mut(position)
    {
        *slot = state;
    }
}

fn add_value(params: &mut Vec<(String, String)>, name: &str, value: &str) {
    if !value.is_empty() {
        params.push((name.to_owned(), value.to_owned()));
    }
}

fn add_checks(
    params: &mut Vec<(String, String)>,
    name: &str,
    checked: &[bool],
    options: &[(&str, &str)],
) {
    for (index, (_, value)) in options.iter().enumerate() {
        if checked.get(index).copied().unwrap_or(false) {
            params.push((name.to_owned(), (*value).to_owned()));
        }
    }
}

fn add_tri_states(
    params: &mut Vec<(String, String)>,
    include_name: &str,
    exclude_name: &str,
    states: &[TriState],
    labels: &[&str],
) {
    for (index, label) in labels.iter().enumerate() {
        match states.get(index) {
            Some(TriState::Include) => params.push((include_name.to_owned(), (*label).to_owned())),
            Some(TriState::Exclude) => params.push((exclude_name.to_owned(), (*label).to_owned())),
            _ => {}
        }
    }
}

fn add_number(params: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Ok(number) = value.trim().parse::<i64>() {
        params.push((name.to_owned(), number.to_string()));
    }
}

fn add_text(params: &mut Vec<(String, String)>, name: &str, value: &str) {
    if !value.trim().is_empty() {
        params.push((name.to_owned(), value.trim().to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filter_list_starts_on_the_site_defaults() {
        let filters = filter_list("");
        assert_eq!(
            filters.first(),
            Some(&Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            })
        );
        assert_eq!(filters.len(), 17);
    }

    #[test]
    fn default_state_matches_the_popular_url() {
        let state = SearchState::new("");
        assert_eq!(state.params(), Vec::<(String, String)>::new());
    }

    #[test]
    fn tristate_and_tags_use_their_parameters() {
        let mut state = SearchState::new("safe");
        state.apply(&FilterChange {
            position: 8,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        });
        state.tags = "Action, -Gore".to_owned();
        let params = state.params();
        assert!(params.contains(&("genre".to_owned(), "Action".to_owned())));
        assert!(params.contains(&("tag".to_owned(), "Action".to_owned())));
        assert!(params.contains(&("xtag".to_owned(), "Gore".to_owned())));
        assert!(params.contains(&("rated".to_owned(), "safe".to_owned())));
    }
}
