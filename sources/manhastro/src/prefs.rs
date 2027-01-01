use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};

const KEY: &str = "englishTitlePref";
const TITLE: &str = "Títulos em inglês";
const SUMMARY: &str = "Use títulos em inglês como principal quando disponível. (Requer ativar \"Atualizar os títulos dos mangás da biblioteca para corresponder à fonte\" em \"Avançado\")";

pub(crate) struct Settings {
    english_title: Mutex<bool>,
}

impl Settings {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            english_title: Mutex::new(false),
        }
    }

    #[must_use]
    pub(crate) fn english_title(&self) -> bool {
        self.english_title.lock().is_ok_and(|enabled| *enabled)
    }

    pub(crate) fn set(&self, position: usize, value: &PrefValue) {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.english_title.lock()
        {
            *guard = *enabled;
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(KEY.to_owned()),
            title: Some(TITLE.to_owned()),
            summary: Some(SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.english_title()),
            default: false,
        }]
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_flips_the_title_source() {
        let settings = Settings::new();
        assert!(!settings.english_title());
        settings.set(0, &PrefValue::Bool(true));
        assert!(settings.english_title());
        settings.set(1, &PrefValue::Bool(false));
        assert!(settings.english_title());
    }

    #[test]
    fn the_preference_mirrors_the_stored_value() {
        let settings = Settings::new();
        settings.set(0, &PrefValue::Bool(true));
        let preferences = settings.preferences();
        let Preference::SwitchPreference {
            key,
            current_value,
            default,
            ..
        } = preferences.first().unwrap()
        else {
            panic!("expected SwitchPreference")
        };
        assert_eq!(key.as_deref(), Some("englishTitlePref"));
        assert_eq!(*current_value, Some(true));
        assert!(!*default);
    }
}
