use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use ext_common::api::{PrefValue, Preference};
use url::Url;

use crate::sites::Site;

pub(crate) struct Settings {
    default_base_url: String,
    custom_base_url: Option<Mutex<String>>,
    allow_adult: AtomicBool,
}

impl Settings {
    pub(crate) fn new(site: &Site) -> Self {
        Self {
            default_base_url: site.base_url.clone(),
            custom_base_url: site
                .custom_base_url
                .then(|| Mutex::new(site.base_url.clone())),
            allow_adult: AtomicBool::new(site.allow_adult),
        }
    }

    pub(crate) fn adult(&self) -> bool {
        self.allow_adult.load(Ordering::Relaxed)
    }

    pub(crate) fn base_url(&self) -> String {
        self.custom_base_url
            .as_ref()
            .and_then(|url| url.lock().ok())
            .map_or_else(|| self.default_base_url.clone(), |url| url.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        match (position, value, &self.custom_base_url) {
            (0, PrefValue::Text(value), Some(url)) => {
                let value = if value.trim().is_empty() {
                    Some(self.default_base_url.clone())
                } else {
                    http_url(&value).map(|url| url.origin().ascii_serialization())
                };
                if let Some(value) = value
                    && let Ok(mut url) = url.lock()
                {
                    *url = value;
                }
            }
            (0, PrefValue::Bool(value), None) | (1, PrefValue::Bool(value), Some(_)) => {
                self.allow_adult.store(value, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let mut preferences = Vec::new();
        if self.custom_base_url.is_some() {
            let current = self.base_url();
            preferences.push(Preference::EditTextPreference {
                key: Some("overrideBaseUrl".to_owned()),
                title: Some("Override base URL".to_owned()),
                summary: Some(current.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: Some(self.default_base_url.clone()),
                dialog_title: Some("Override base URL".to_owned()),
                dialog_message: Some("Enter a new base URL. Leave blank to reset.".to_owned()),
                text: None,
            });
        }
        preferences.push(Preference::CheckBoxPreference {
            key: Some("adult".to_owned()),
            title: Some("Show adult content".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.adult()),
            default: true,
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
    fn custom_url_and_adult_preferences_keep_their_positions() {
        let site = crate::sites::site("foolslidecustomizable").unwrap();
        let settings = Settings::new(&site);
        settings.set(
            0,
            PrefValue::Text("http://example.org:8080/series/".to_owned()),
        );
        settings.set(1, PrefValue::Bool(false));
        assert_eq!(settings.base_url(), "http://example.org:8080");
        assert!(!settings.adult());
        settings.set(0, PrefValue::Text("file:///tmp/test".to_owned()));
        assert_eq!(settings.base_url(), "http://example.org:8080");
        settings.set(0, PrefValue::Text(String::new()));
        assert_eq!(settings.base_url(), site.base_url);
    }
}
