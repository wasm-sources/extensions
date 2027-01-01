use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

use crate::sites::Site;

pub(crate) struct Settings {
    lang: String,
    default_base_url: String,
    custom_base_url: Option<Mutex<String>>,
}

impl Settings {
    pub(crate) fn new(site: &Site) -> Self {
        Self {
            lang: site.lang.clone(),
            default_base_url: site.base_url.clone(),
            custom_base_url: site
                .custom_base_url
                .then(|| Mutex::new(site.base_url.clone())),
        }
    }

    pub(crate) fn base_url(&self) -> String {
        self.custom_base_url
            .as_ref()
            .and_then(|url| url.lock().ok())
            .map_or_else(|| self.default_base_url.clone(), |url| url.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text), Some(url)) = (position, value, &self.custom_base_url) else {
            return;
        };
        let sanitized = if text.trim().is_empty() {
            Some(self.default_base_url.clone())
        } else {
            http_url(&text).map(|parsed| parsed.origin().ascii_serialization())
        };
        if let Some(next) = sanitized
            && let Ok(mut guard) = url.lock()
        {
            *guard = next;
        }
    }

    pub(crate) fn preferences(&self) -> Vec<Preference> {
        if self.custom_base_url.is_none() {
            return Vec::new();
        }
        let current = self.base_url();
        let (title, message) = labels(&self.lang);
        vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some(title.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.default_base_url.clone()),
            dialog_title: Some(title.to_owned()),
            dialog_message: Some(message.to_owned()),
            text: None,
        }]
    }
}

fn labels(lang: &str) -> (&'static str, &'static str) {
    match lang {
        "ru" => (
            "Домен",
            "Оставьте пустым, чтобы использовать домен по умолчанию",
        ),
        _ => ("Custom Base URL", "Leave blank to use the default URL."),
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}
