use ext_common::api::Preference;

const MIRROR_KEY: &str = "preferred_mirror";
const MIRROR_ENTRIES: [&str; 2] = ["comick.live", "comick.art"];
const LANGUAGE_KEY: &str = "language_whitelist";
const LANGUAGES: [(&str, &str); 64] = [
    ("English", "en"),
    ("Portuguese (Brazil)", "pt-br"),
    ("Spanish (Latin America)", "es-419"),
    ("Russian", "ru"),
    ("Vietnamese", "vi"),
    ("French", "fr"),
    ("Polish", "pl"),
    ("Indonesian", "id"),
    ("Turkish", "tr"),
    ("Italian", "it"),
    ("Spanish (Spain)", "es"),
    ("Ukrainian", "uk"),
    ("Arabic", "ar"),
    ("Chinese (Hong Kong)", "zh-hk"),
    ("Hungarian", "hu"),
    ("Chinese", "zh"),
    ("German", "de"),
    ("Korean", "ko"),
    ("Thai", "th"),
    ("Catalan", "ca"),
    ("Bulgarian", "bg"),
    ("Persian", "fa"),
    ("Romanian", "ro"),
    ("Czech", "cs"),
    ("Mongolian", "mn"),
    ("Portuguese (Portugal)", "pt"),
    ("Hebrew", "he"),
    ("Hindi", "hi"),
    ("Filipino", "tl"),
    ("Malay", "ms"),
    ("Finnish", "fi"),
    ("Basque", "eu"),
    ("Kazakh", "kk"),
    ("Serbian", "sr"),
    ("Burmese", "my"),
    ("Japanese", "ja"),
    ("Greek", "el"),
    ("Dutch", "nl"),
    ("Bengali", "bn"),
    ("Uzbek", "uz"),
    ("Esperanto", "eo"),
    ("Georgian", "ka"),
    ("Lithuanian", "lt"),
    ("Danish", "da"),
    ("Tamil", "ta"),
    ("Swedish", "sv"),
    ("Belarusian", "be"),
    ("Galician", "gl"),
    ("Chuvash", "cv"),
    ("Croatian", "hr"),
    ("Latin", "la"),
    ("Urdu", "ur"),
    ("Nepali", "ne"),
    ("Norwegian", "no"),
    ("Albanian", "sq"),
    ("Irish", "ga"),
    ("Javanese", "jv"),
    ("Telugu", "te"),
    ("Slovene", "sl"),
    ("Estonian", "et"),
    ("Azerbaijani", "az"),
    ("Slovak", "sk"),
    ("Afrikaans", "af"),
    ("Latvian", "lv"),
];

pub(crate) fn default_languages() -> Vec<String> {
    vec!["en".to_owned()]
}

pub(crate) fn preferences(mirror: usize, languages: &[String]) -> Vec<Preference> {
    let mirror = mirror.min(MIRROR_ENTRIES.len() - 1);
    vec![
        Preference::ListPreference {
            key: Some(MIRROR_KEY.to_owned()),
            title: Some("Preferred Mirror".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(mirror.to_string()),
            default: Some("0".to_owned()),
            entries: MIRROR_ENTRIES
                .iter()
                .map(|&entry| entry.to_owned())
                .collect(),
            entry_values: (0..MIRROR_ENTRIES.len())
                .map(|index| index.to_string())
                .collect(),
        },
        Preference::MultiSelectListPreference {
            key: Some(LANGUAGE_KEY.to_owned()),
            title: Some("Chapter Languages".to_owned()),
            summary: Some("Leave empty for All".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(languages.to_vec()),
            default: Some(default_languages()),
            dialog_title: None,
            dialog_message: None,
            entries: LANGUAGES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: LANGUAGES
                .iter()
                .map(|(_, code)| (*code).to_owned())
                .collect(),
        },
    ]
}
