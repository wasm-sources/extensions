use std::collections::{BTreeMap, HashSet};

use ext_common::api::{PrefValue, Preference};

pub const CONTENT_RATING_KEY: &str = "pref_content_rating";
pub const CONTENT_RATING_DEFAULT: &str = "safe";
pub const CONTENT_RATINGS: [&str; 3] = ["safe", "fifteenplus", "eighteenplus"];
pub const CONTENT_RATING_LABELS: [&str; 3] = ["Safe", "Fifteen Plus", "Eighteen Plus"];

pub const PORN_PREF: &str = "pref_show_pornographic";
pub const DISTURBING_PREF: &str = "pref_show_disturbing";
pub const GENRES_ID_PREF: &str = "pref_genre_id_exclude";
pub const FORMATS_PREF: &str = "pref_format_exclude";
pub const SOURCE_DISPLAY_MODE: &str = "pref_source_display_mode";
pub const SOURCE_DISPLAY_MODE_DEFAULT: &str = "all";
pub const SHOW_EDITION: &str = "pref_show_edition";
pub const SHOW_SOURCE: &str = "pref_show_source";
pub const CLEAN_TITLE: &str = "pref_clean_title";
pub const SHOW_DETAILS: &str = "pref_show_details";
pub const DATA_SAVER: &str = "data_saver_default";
pub const CHAPTER_TITLE_MODE: &str = "chapter_title_mode";
pub const CHAPTER_TITLE_MODE_DEFAULT: &str = "optional";

pub const FORMAT_OPTIONS: [&str; 5] = ["Manga", "Manhwa", "Manhua", "Comic", "Other"];

pub const CHAPTER_TITLE_MODES: [&str; 4] = ["optional", "always", "vol_local", "vol_chapter"];
pub const CHAPTER_TITLE_MODE_NAMES: [&str; 4] = [
    "Title only (e.g. 'Manga Title' / 'Ch.5')",
    "Ch.X + title (e.g. 'Ch.5 Manga Title')",
    "Vol.X Ch.Y (e.g. 'Vol.1 Ch.5')",
    "Vol.X Ch.Y + title (e.g. 'Vol.1 Ch.5 Manga Title')",
];

#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors upstream Kagane switch preferences"
)]
pub struct Prefs {
    pub content_rating: String,
    pub pornographic_stored: Option<bool>,
    pub disturbing_stored: Option<bool>,
    pub excluded_genre_ids: HashSet<String>,
    pub excluded_formats: HashSet<String>,
    pub source_display_mode: String,
    pub show_edition: bool,
    pub show_source: bool,
    pub clean_title: bool,
    pub show_details: bool,
    pub data_saver: bool,
    pub chapter_title_mode: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            content_rating: CONTENT_RATING_DEFAULT.to_owned(),
            pornographic_stored: None,
            disturbing_stored: None,
            excluded_genre_ids: HashSet::new(),
            excluded_formats: HashSet::new(),
            source_display_mode: SOURCE_DISPLAY_MODE_DEFAULT.to_owned(),
            show_edition: false,
            show_source: false,
            clean_title: false,
            show_details: true,
            data_saver: false,
            chapter_title_mode: CHAPTER_TITLE_MODE_DEFAULT.to_owned(),
        }
    }
}

impl Prefs {
    pub fn content_ratings(&self) -> Vec<&'static str> {
        let normalized = match self.content_rating.as_str() {
            "safe" => "safe",
            "fifteenplus" | "suggestive" => "fifteenplus",
            "eighteenplus" | "erotica" | "pornographic" => "eighteenplus",
            _ => CONTENT_RATING_DEFAULT,
        };
        let idx = CONTENT_RATINGS
            .iter()
            .position(|&r| r == normalized)
            .unwrap_or(0);
        CONTENT_RATINGS[..=idx].to_vec()
    }

    pub fn is_eighteen_plus(&self) -> bool {
        self.content_ratings().last().copied() == Some("eighteenplus")
    }

    pub fn show_pornographic(&self) -> bool {
        self.is_eighteen_plus() && self.pornographic_stored.unwrap_or(false)
    }

    pub fn show_disturbing(&self) -> bool {
        self.is_eighteen_plus() && self.disturbing_stored.unwrap_or(false)
    }

    pub fn show_edition(&self) -> bool {
        !self.clean_title && self.show_edition
    }

    pub fn show_source(&self) -> bool {
        !self.clean_title && self.show_source
    }

    pub fn apply_position(&mut self, position: usize, value: PrefValue) {
        match (position, value) {
            (0, PrefValue::Text(v)) => self.content_rating = v,
            (1, PrefValue::Bool(v)) => self.pornographic_stored = Some(v),
            (2, PrefValue::Bool(v)) => self.disturbing_stored = Some(v),
            (3, PrefValue::Multi(v)) => self.excluded_genre_ids = v.into_iter().collect(),
            (4, PrefValue::Multi(v)) => self.excluded_formats = v.into_iter().collect(),
            (5, PrefValue::Text(v)) => self.source_display_mode = v,
            (6, PrefValue::Bool(v)) => self.show_edition = v,
            (7, PrefValue::Bool(v)) => self.show_source = v,
            (8, PrefValue::Bool(v)) => self.clean_title = v,
            (9, PrefValue::Bool(v)) => self.show_details = v,
            (10, PrefValue::Bool(v)) => self.data_saver = v,
            (11, PrefValue::Text(v)) => self.chapter_title_mode = v,
            _ => {}
        }
    }

    pub fn to_preferences(&self, genres: &BTreeMap<String, String>) -> Vec<Preference> {
        let mut prefs = self.content_and_exclude_prefs(genres);
        prefs.extend(self.display_and_reader_prefs());
        prefs
    }

    fn content_and_exclude_prefs(&self, genres: &BTreeMap<String, String>) -> Vec<Preference> {
        let eighteen_plus = self.is_eighteen_plus();
        let genre_entries: Vec<String> = genres.values().cloned().collect();
        let genre_values: Vec<String> = genres.keys().cloned().collect();
        let genre_summary = genres
            .iter()
            .filter(|(id, _)| self.excluded_genre_ids.contains(*id))
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let format_summary = FORMAT_OPTIONS
            .iter()
            .filter(|&&opt| self.excluded_formats.contains(opt))
            .copied()
            .collect::<Vec<_>>()
            .join(", ");

        vec![
            Preference::ListPreference {
                key: Some(CONTENT_RATING_KEY.to_owned()),
                title: Some("Content Rating".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.content_rating.clone()),
                default: Some(CONTENT_RATING_DEFAULT.to_owned()),
                entries: CONTENT_RATING_LABELS
                    .iter()
                    .map(|&s| s.to_owned())
                    .collect(),
                entry_values: CONTENT_RATINGS.iter().map(|&s| s.to_owned()).collect(),
            },
            Preference::SwitchPreference {
                key: Some(PORN_PREF.to_owned()),
                title: Some("Show pornographic".to_owned()),
                summary: Some("Sexually explicit content".to_owned()),
                visible: eighteen_plus,
                enabled: true,
                current_value: Some(self.pornographic_stored.unwrap_or(true)),
                default: true,
            },
            Preference::SwitchPreference {
                key: Some(DISTURBING_PREF.to_owned()),
                title: Some("Show disturbing".to_owned()),
                summary: Some(
                    "Series marked disturbing, such as graphic violence or abuse".to_owned(),
                ),
                visible: eighteen_plus,
                enabled: true,
                current_value: Some(self.disturbing_stored.unwrap_or(true)),
                default: true,
            },
            Preference::MultiSelectListPreference {
                key: Some(GENRES_ID_PREF.to_owned()),
                title: Some("Exclude Genres".to_owned()),
                summary: Some(genre_summary),
                visible: true,
                enabled: !genres.is_empty(),
                current_value: Some(self.excluded_genre_ids.iter().cloned().collect()),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: genre_entries,
                entry_values: genre_values,
            },
            Preference::MultiSelectListPreference {
                key: Some(FORMATS_PREF.to_owned()),
                title: Some("Exclude Formats".to_owned()),
                summary: Some(format_summary),
                visible: true,
                enabled: true,
                current_value: Some(self.excluded_formats.iter().cloned().collect()),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: FORMAT_OPTIONS.iter().map(|&s| s.to_owned()).collect(),
                entry_values: FORMAT_OPTIONS.iter().map(|&s| s.to_owned()).collect(),
            },
        ]
    }

    fn display_and_reader_prefs(&self) -> Vec<Preference> {
        vec![
            Preference::ListPreference {
                key: Some(SOURCE_DISPLAY_MODE.to_owned()),
                title: Some("Source Display Selection".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.source_display_mode.clone()),
                default: Some(SOURCE_DISPLAY_MODE_DEFAULT.to_owned()),
                entries: vec![
                    "Show All (Official + Scanlations)".to_owned(),
                    "Official Sources Only".to_owned(),
                ],
                entry_values: vec!["all".to_owned(), "official".to_owned()],
            },
            Preference::SwitchPreference {
                key: Some(SHOW_EDITION.to_owned()),
                title: Some("Show edition name in title".to_owned()),
                summary: None,
                visible: true,
                enabled: !self.clean_title,
                current_value: Some(self.show_edition),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(SHOW_SOURCE.to_owned()),
                title: Some("Show source name in title".to_owned()),
                summary: None,
                visible: true,
                enabled: !self.clean_title,
                current_value: Some(self.show_source),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(CLEAN_TITLE.to_owned()),
                title: Some("Clean title".to_owned()),
                summary: Some(
                    "Removes extra brackets or parentheses in title (Disables others)".to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.clean_title),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(SHOW_DETAILS.to_owned()),
                title: Some("Show details in description".to_owned()),
                summary: Some(
                    "Rating, content rating, format, languages, year, volumes, views and links"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.show_details),
                default: true,
            },
            Preference::SwitchPreference {
                key: Some(DATA_SAVER.to_owned()),
                title: Some("Data saver".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(self.data_saver),
                default: false,
            },
            Preference::ListPreference {
                key: Some(CHAPTER_TITLE_MODE.to_owned()),
                title: Some("Chapter title format".to_owned()),
                summary: Some("How the chapter title should be displayed".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.chapter_title_mode.clone()),
                default: Some(CHAPTER_TITLE_MODE_DEFAULT.to_owned()),
                entries: CHAPTER_TITLE_MODE_NAMES
                    .iter()
                    .map(|&s| s.to_owned())
                    .collect(),
                entry_values: CHAPTER_TITLE_MODES.iter().map(|&s| s.to_owned()).collect(),
            },
        ]
    }
}
