use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};

const PREF_MIRROR: &str = "preferred_mirror";
const PREF_SCOPE: &str = "pref_scope";

pub(crate) const MIRRORS: &[(&str, &str); 3] = &[
    ("comicaso.co", "https://comicaso.co"),
    ("comicaso.cc", "https://comicaso.cc"),
    ("comicaso.one", "https://comicaso.one"),
];

const SCOPES: &[(&str, &str); 3] = &[("Umum", "general"), ("Dewasa", "adult"), ("Semua", "all")];

pub(crate) struct Settings {
    mirror_index: Mutex<usize>,
    scope: Mutex<String>,
}

impl Settings {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            mirror_index: Mutex::new(0),
            scope: Mutex::new(SCOPES[0].1.to_owned()),
        }
    }

    #[must_use]
    pub(crate) fn base_url(&self) -> String {
        let index = self
            .mirror_index
            .lock()
            .map_or(0, |index| *index)
            .min(MIRRORS.len() - 1);
        MIRRORS.get(index).unwrap_or(&MIRRORS[0]).1.to_owned()
    }

    #[must_use]
    pub(crate) fn scope(&self) -> String {
        self.scope
            .lock()
            .map_or_else(|_error| SCOPES[0].1.to_owned(), |scope| scope.clone())
    }

    fn mirror_value(&self) -> usize {
        self.mirror_index.lock().map_or(0, |index| *index)
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let PrefValue::Text(raw) = value else {
            return;
        };
        match position {
            0 => {
                if let Ok(mut guard) = self.mirror_index.lock() {
                    let parsed = raw.parse::<usize>().unwrap_or(0);
                    *guard = parsed.min(MIRRORS.len() - 1);
                }
            }
            1 => {
                let scope = SCOPES
                    .iter()
                    .find(|(_, value)| *value == raw)
                    .map_or(SCOPES[0].1, |(_, value)| *value);
                if let Ok(mut guard) = self.scope.lock() {
                    guard.clear();
                    guard.push_str(scope);
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        vec![
            Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("Preferred Mirror".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.mirror_value().to_string()),
                default: Some("0".to_owned()),
                entries: MIRRORS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
            },
            Preference::ListPreference {
                key: Some(PREF_SCOPE.to_owned()),
                title: Some("Koleksi".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.scope()),
                default: Some(SCOPES[0].1.to_owned()),
                entries: SCOPES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: SCOPES
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_and_scope_preferences_round_trip() {
        let settings = Settings::new();
        assert_eq!(settings.base_url(), "https://comicaso.co");
        assert_eq!(settings.preferences().len(), 2);
        settings.set(0, PrefValue::Text("2".to_owned()));
        assert_eq!(settings.base_url(), "https://comicaso.one");
        settings.set(0, PrefValue::Text("9".to_owned()));
        assert_eq!(settings.base_url(), "https://comicaso.one");
        settings.set(1, PrefValue::Text("adult".to_owned()));
        assert_eq!(settings.scope(), "adult");
        settings.set(1, PrefValue::Text("unknown".to_owned()));
        assert_eq!(settings.scope(), "general");
    }
}
