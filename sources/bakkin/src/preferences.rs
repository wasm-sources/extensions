use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

use crate::sites::Site;

pub(crate) struct Settings {
    default_base_url: String,
    custom_base_url: Option<Mutex<String>>,
    quality: Mutex<String>,
}

impl Settings {
    #[must_use]
    pub(crate) fn new(site: &Site) -> Self {
        Self {
            default_base_url: site.base_url.clone(),
            custom_base_url: site
                .custom_base_url
                .then(|| Mutex::new(site.base_url.clone())),
            quality: Mutex::new(String::new()),
        }
    }

    #[must_use]
    pub(crate) fn base_url(&self) -> String {
        self.custom_base_url
            .as_ref()
            .and_then(|url| url.lock().ok())
            .map_or_else(|| self.default_base_url.clone(), |url| url.clone())
    }

    #[must_use]
    pub(crate) fn quality(&self) -> String {
        self.quality
            .lock()
            .ok()
            .map_or_else(String::new, |quality| quality.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        match (position, value, &self.custom_base_url) {
            (0, PrefValue::Text(value), Some(url)) => {
                let sanitized = if value.trim().is_empty() {
                    Some(self.default_base_url.clone())
                } else {
                    http_url(&value).map(|parsed| parsed.origin().ascii_serialization())
                };
                if let Some(sanitized) = sanitized
                    && let Ok(mut url) = url.lock()
                {
                    *url = sanitized;
                }
            }
            (0, PrefValue::Text(value), None) | (1, PrefValue::Text(value), Some(_)) => {
                if (value.is_empty() || value == "?fullsize")
                    && let Ok(mut quality) = self.quality.lock()
                {
                    *quality = value;
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let mut preferences = Vec::new();
        if self.custom_base_url.is_some() {
            let current = self.base_url();
            preferences.push(Preference::EditTextPreference {
                key: Some("overrideBaseUrl".to_owned()),
                title: Some("Custom Base URL".to_owned()),
                summary: Some(current.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: Some(self.default_base_url.clone()),
                dialog_title: Some("Custom Base URL".to_owned()),
                dialog_message: Some("Leave blank to use the default URL.".to_owned()),
                text: None,
            });
        }
        preferences.push(Preference::ListPreference {
            key: Some("quality".to_owned()),
            title: Some("Image quality".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.quality()),
            default: Some(String::new()),
            entries: vec!["Original".to_owned(), "Compressed".to_owned()],
            entry_values: vec!["?fullsize".to_owned(), String::new()],
        });
        preferences
    }
}

pub(crate) fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_url_and_quality_preferences_keep_their_positions() {
        let site = crate::sites::site("bakkinselfhosted").unwrap();
        let settings = Settings::new(&site);
        assert_eq!(settings.preferences().len(), 2);

        settings.set(
            0,
            PrefValue::Text("http://example.org:8080/reader/".to_owned()),
        );
        settings.set(1, PrefValue::Text("?fullsize".to_owned()));
        assert_eq!(settings.base_url(), "http://example.org:8080");
        assert_eq!(settings.quality(), "?fullsize");

        settings.set(0, PrefValue::Text("file:///tmp/test".to_owned()));
        assert_eq!(settings.base_url(), "http://example.org:8080");

        settings.set(0, PrefValue::Text(String::new()));
        assert_eq!(settings.base_url(), site.base_url);
    }

    #[test]
    fn static_site_only_exposes_quality_preference() {
        let site = crate::sites::site("bakkin").unwrap();
        let settings = Settings::new(&site);
        assert_eq!(settings.preferences().len(), 1);
        settings.set(0, PrefValue::Text("?fullsize".to_owned()));
        assert_eq!(settings.quality(), "?fullsize");
        settings.set(0, PrefValue::Text(String::new()));
        assert_eq!(settings.quality(), "");
    }
}
