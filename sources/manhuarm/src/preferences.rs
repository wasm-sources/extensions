use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};

const FONT_SIZE_PREF: &str = "fontSizePref";
const DIALOG_BOX_SCALE_PREF: &str = "dialogBoxScalePref";
const FONT_NAME_PREF: &str = "fontNamePref";
const DISABLE_WORD_BREAK_PREF: &str = "disableWordBreakPref";
const CUSTOM_UA_PREF: &str = "customUserAgentPref";

const DEFAULT_FONT_SIZE: &str = "28";
const DEFAULT_DIALOG_BOX_SCALE: &str = "1.0";
const DEFAULT_FONT_NAME: &str = "comic_neue_bold";
const DEVICE_FONT: &str = "device:";

const FONT_SIZES: [&str; 24] = [
    "12", "13", "14", "15", "16", "18", "20", "21", "22", "24", "26", "28", "32", "36", "40", "42",
    "44", "48", "54", "60", "72", "80", "88", "96",
];
const DIALOG_BOX_SCALES: [&str; 11] = [
    "1.0", "1.1", "1.2", "1.3", "1.4", "1.5", "1.6", "1.7", "1.8", "1.9", "2.0",
];
const FONTS: [(&str, &str); 4] = [
    ("Device", DEVICE_FONT),
    ("Anime Ace", "animeace2_regular"),
    ("Comic Neue", DEFAULT_FONT_NAME),
    ("Coming Soon", "coming_soon_regular"),
];

const FONT_SIZE_TITLE: &str = "Font size";
const FONT_SIZE_SUMMARY: &str = "Font changes will not be applied to downloaded or cached chapters. The font size will be adjusted according to the size of the dialog box.";
const DIALOG_BOX_SCALE_TITLE: &str = "Dialog box scale";
const DIALOG_BOX_SCALE_SUMMARY: &str = "Customize the size of the dialog box. This can be useful if you want larger fonts. Setting a value greater than 1.0x will cause the text to overflow the expected dialog box";
const FONT_NAME_TITLE: &str = "Font name";
const FONT_NAME_SUMMARY: &str = "Customize dialogues by choosing your preferred font. To apply the change to chapters that have already been read, you will need to clear the chapter cache in \"More > Data and storage > Clear chapter cache\". Font changes will not affect downloaded chapters";
const WORD_BREAK_TITLE: &str = "⚠ Disable word break";
const WORD_BREAK_SUMMARY: &str =
    "This feature prevents words from being automatically broken in the middle of a line.";
const USER_AGENT_TITLE: &str = "Custom User-Agent";
const USER_AGENT_SUMMARY: &str =
    "Set a custom User-Agent for requests. Leave blank to use the default.";

#[derive(Clone)]
struct Settings {
    font_size: String,
    dialog_box_scale: String,
    font_name: String,
    disable_word_break: bool,
    custom_user_agent: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_FONT_SIZE.to_owned(),
            dialog_box_scale: DEFAULT_DIALOG_BOX_SCALE.to_owned(),
            font_name: DEFAULT_FONT_NAME.to_owned(),
            disable_word_break: false,
            custom_user_agent: String::new(),
        }
    }
}

pub(crate) struct Preferences {
    font_settings: bool,
    settings: Mutex<Settings>,
}

impl Preferences {
    #[must_use]
    pub(crate) fn new(lang: &str) -> Self {
        Self {
            font_settings: lang != "ar",
            settings: Mutex::new(Settings::default()),
        }
    }

    fn keys(&self) -> Vec<&'static str> {
        let mut keys = vec![FONT_SIZE_PREF, DIALOG_BOX_SCALE_PREF];
        if self.font_settings {
            keys.push(FONT_NAME_PREF);
        }
        keys.push(DISABLE_WORD_BREAK_PREF);
        keys.push(CUSTOM_UA_PREF);
        keys
    }

    fn current(&self) -> Settings {
        self.settings
            .lock()
            .map_or_else(|_| Settings::default(), |guard| guard.clone())
    }

    #[must_use]
    pub(crate) fn list(&self) -> Vec<Preference> {
        let settings = self.current();
        let mut prefs = vec![
            font_size_pref(&settings.font_size),
            dialog_box_scale_pref(&settings.dialog_box_scale),
        ];
        if self.font_settings {
            prefs.push(font_name_pref(&settings.font_name));
        }
        prefs.push(Preference::SwitchPreference {
            key: Some(DISABLE_WORD_BREAK_PREF.to_owned()),
            title: Some(WORD_BREAK_TITLE.to_owned()),
            summary: Some(WORD_BREAK_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(settings.disable_word_break),
            default: false,
        });
        prefs.push(Preference::EditTextPreference {
            key: Some(CUSTOM_UA_PREF.to_owned()),
            title: Some(USER_AGENT_TITLE.to_owned()),
            summary: Some(USER_AGENT_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(settings.custom_user_agent),
            default: Some(String::new()),
            dialog_title: None,
            dialog_message: None,
            text: None,
        });
        prefs
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) -> Vec<Preference> {
        let key = self.keys().get(position).copied();
        if let Ok(mut guard) = self.settings.lock() {
            apply(&mut guard, key, value);
        }
        self.list()
    }
}

fn apply(settings: &mut Settings, key: Option<&str>, value: PrefValue) {
    match (key, value) {
        (Some(FONT_SIZE_PREF), PrefValue::Text(text)) => settings.font_size = text,
        (Some(DIALOG_BOX_SCALE_PREF), PrefValue::Text(text)) => settings.dialog_box_scale = text,
        (Some(FONT_NAME_PREF), PrefValue::Text(text)) => settings.font_name = text,
        (Some(DISABLE_WORD_BREAK_PREF), PrefValue::Bool(flag)) => {
            settings.disable_word_break = flag;
        }
        (Some(CUSTOM_UA_PREF), PrefValue::Text(text)) => {
            text.trim().clone_into(&mut settings.custom_user_agent);
        }
        _ => {}
    }
}

fn font_size_pref(current: &str) -> Preference {
    let entries = FONT_SIZES
        .iter()
        .map(|size| {
            let suffix = if *size == DEFAULT_FONT_SIZE {
                " - Default"
            } else {
                ""
            };
            format!("{size}pt{suffix}")
        })
        .collect();
    list_pref(
        FONT_SIZE_PREF,
        FONT_SIZE_TITLE,
        FONT_SIZE_SUMMARY,
        current,
        DEFAULT_FONT_SIZE,
        entries,
        FONT_SIZES.iter().map(|size| (*size).to_owned()).collect(),
    )
}

fn dialog_box_scale_pref(current: &str) -> Preference {
    let entries = DIALOG_BOX_SCALES
        .iter()
        .map(|scale| {
            let suffix = if *scale == DEFAULT_DIALOG_BOX_SCALE {
                " - Default"
            } else {
                ""
            };
            format!("{scale}x{suffix}")
        })
        .collect();
    list_pref(
        DIALOG_BOX_SCALE_PREF,
        DIALOG_BOX_SCALE_TITLE,
        DIALOG_BOX_SCALE_SUMMARY,
        current,
        DEFAULT_DIALOG_BOX_SCALE,
        entries,
        DIALOG_BOX_SCALES
            .iter()
            .map(|scale| (*scale).to_owned())
            .collect(),
    )
}

fn font_name_pref(current: &str) -> Preference {
    let entries = FONTS
        .iter()
        .map(|(label, value)| {
            let suffix = if *value == DEFAULT_FONT_NAME {
                " - Default"
            } else {
                ""
            };
            format!("{label}{suffix}")
        })
        .collect();
    list_pref(
        FONT_NAME_PREF,
        FONT_NAME_TITLE,
        FONT_NAME_SUMMARY,
        current,
        DEFAULT_FONT_NAME,
        entries,
        FONTS.iter().map(|(_, value)| (*value).to_owned()).collect(),
    )
}

fn list_pref(
    key: &str,
    title: &str,
    summary: &str,
    current: &str,
    default: &str,
    entries: Vec<String>,
    entry_values: Vec<String>,
) -> Preference {
    Preference::ListPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(format!("{summary}\n\t* %s")),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some(default.to_owned()),
        entries,
        entry_values,
    }
}
