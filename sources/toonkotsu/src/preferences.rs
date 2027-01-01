use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};

pub(crate) const DEFAULT_PREFERRED_GROUPS: &str = "Official";
pub(crate) const ONE_PER_GROUP: &str = "group";
pub(crate) const ONE_PER_CHAPTER: &str = "chapter";
pub(crate) const ALL_UPLOADS: &str = "all";

#[derive(Clone)]
struct State {
    show_adult: bool,
    english_covers: bool,
    blocked_tags: String,
    chapter_list: String,
    preferred_groups: String,
    hidden_groups: String,
    spoiler_tags: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            show_adult: false,
            english_covers: true,
            blocked_tags: String::new(),
            chapter_list: ONE_PER_GROUP.to_owned(),
            preferred_groups: DEFAULT_PREFERRED_GROUPS.to_owned(),
            hidden_groups: String::new(),
            spoiler_tags: false,
        }
    }
}

pub(crate) struct Settings {
    state: Mutex<State>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
        }
    }
}

impl Settings {
    fn snapshot(&self) -> State {
        self.state.lock().map_or_default(|guard| guard.clone())
    }

    pub(crate) fn show_adult(&self) -> bool {
        self.snapshot().show_adult
    }

    pub(crate) fn english_covers(&self) -> bool {
        self.snapshot().english_covers
    }

    pub(crate) fn spoiler_tags(&self) -> bool {
        self.snapshot().spoiler_tags
    }

    pub(crate) fn chapter_list(&self) -> String {
        self.snapshot().chapter_list
    }

    pub(crate) fn blocked_tags(&self) -> Vec<String> {
        comma_list(&self.snapshot().blocked_tags)
    }

    pub(crate) fn preferred_groups(&self) -> Vec<String> {
        comma_list(&self.snapshot().preferred_groups)
    }

    pub(crate) fn hidden_groups(&self) -> Vec<String> {
        comma_list(&self.snapshot().hidden_groups)
    }

    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let state = self.snapshot();
        vec![
            Preference::SwitchPreference {
                key: Some("show_hentai".to_owned()),
                title: Some("Show 18+ content".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(state.show_adult),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some("pref_english_covers".to_owned()),
                title: Some("Prefer English covers".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(state.english_covers),
                default: true,
            },
            Preference::EditTextPreference {
                key: Some("pref_excluded_tags".to_owned()),
                title: Some("Blocked tags".to_owned()),
                summary: Some("Tag names, comma-separated".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(state.blocked_tags),
                default: Some(String::new()),
                dialog_title: Some("Blocked tags".to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::ListPreference {
                key: Some("pref_chapter_list".to_owned()),
                title: Some("Chapter list".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(state.chapter_list.clone()),
                default: Some(ONE_PER_GROUP.to_owned()),
                entries: vec![
                    "One per group".to_owned(),
                    "One per chapter".to_owned(),
                    "All uploads".to_owned(),
                ],
                entry_values: vec![
                    ONE_PER_GROUP.to_owned(),
                    ONE_PER_CHAPTER.to_owned(),
                    ALL_UPLOADS.to_owned(),
                ],
            },
            Preference::EditTextPreference {
                key: Some("pref_preferred_groups".to_owned()),
                title: Some("Preferred groups".to_owned()),
                summary: Some(format!(
                    "Group names, comma-separated. Default: {DEFAULT_PREFERRED_GROUPS}"
                )),
                visible: true,
                enabled: state.chapter_list == ONE_PER_CHAPTER,
                current_value: Some(state.preferred_groups),
                default: Some(DEFAULT_PREFERRED_GROUPS.to_owned()),
                dialog_title: Some("Preferred groups".to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some("pref_hidden_groups".to_owned()),
                title: Some("Blocked groups".to_owned()),
                summary: Some("Group names, comma-separated".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(state.hidden_groups),
                default: Some(String::new()),
                dialog_title: Some("Blocked groups".to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::SwitchPreference {
                key: Some("pref_spoiler_tags".to_owned()),
                title: Some("Show spoiler tags".to_owned()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(state.spoiler_tags),
                default: false,
            },
        ]
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        match (position, value) {
            (0, PrefValue::Bool(val)) => state.show_adult = val,
            (1, PrefValue::Bool(val)) => state.english_covers = val,
            (2, PrefValue::Text(val)) => state.blocked_tags = val,
            (3, PrefValue::Text(val)) => state.chapter_list = val,
            (4, PrefValue::Text(val)) => state.preferred_groups = val,
            (5, PrefValue::Text(val)) => state.hidden_groups = val,
            (6, PrefValue::Bool(val)) => state.spoiler_tags = val,
            _ => {}
        }
    }
}

fn comma_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}
