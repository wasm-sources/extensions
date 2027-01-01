use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};

pub(crate) const MIRROR_KEY: &str = "preferred_mirror";
pub(crate) const MIRRORS: &[&str; 2] = &["https://zonatmo.to", "https://otakuteca.net"];

pub(crate) struct Settings {
    mirror: Mutex<usize>,
}

impl Settings {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            mirror: Mutex::new(0),
        }
    }

    #[must_use]
    pub(crate) fn base_url(&self) -> String {
        let index = self
            .mirror
            .lock()
            .map_or(0, |index| *index)
            .min(MIRRORS.len() - 1);
        MIRRORS.get(index).copied().unwrap_or_default().to_owned()
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(raw)) = (position, value) else {
            return;
        };
        let parsed = raw.parse::<usize>().unwrap_or(0);
        if let Ok(mut guard) = self.mirror.lock() {
            *guard = parsed.min(MIRRORS.len() - 1);
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let current = self
            .mirror
            .lock()
            .map_or(0, |index| *index)
            .min(MIRRORS.len() - 1);
        vec![Preference::ListPreference {
            key: Some(MIRROR_KEY.to_owned()),
            title: Some("Dominio preferido".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current.to_string()),
            default: Some("0".to_owned()),
            entries: MIRRORS
                .iter()
                .map(|url| url.trim_start_matches("https://").to_owned())
                .collect(),
            entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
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
    fn the_mirror_index_selects_the_base_url() {
        let settings = Settings::new();
        assert_eq!(settings.base_url(), "https://zonatmo.to");
        settings.set(0, PrefValue::Text("1".to_owned()));
        assert_eq!(settings.base_url(), "https://otakuteca.net");
        settings.set(0, PrefValue::Text("9".to_owned()));
        assert_eq!(settings.base_url(), "https://otakuteca.net");
        settings.set(1, PrefValue::Text("0".to_owned()));
        assert_eq!(settings.base_url(), "https://otakuteca.net");
    }

    #[test]
    fn the_preference_lists_the_mirror_hosts() {
        let preferences = Settings::new().preferences();
        let Preference::ListPreference {
            key,
            entries,
            entry_values,
            current_value,
            ..
        } = preferences.first().unwrap()
        else {
            panic!("expected ListPreference")
        };
        assert_eq!(key.as_deref(), Some(MIRROR_KEY));
        assert_eq!(
            entries,
            &["zonatmo.to".to_owned(), "otakuteca.net".to_owned()]
        );
        assert_eq!(entry_values, &["0".to_owned(), "1".to_owned()]);
        assert_eq!(current_value.as_deref(), Some("0"));
    }
}
