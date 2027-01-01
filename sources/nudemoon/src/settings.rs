use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

const KEY: &str = "overrideBaseUrl";
const TITLE: &str = "Домен";
const DIALOG_MESSAGE: &str = "Оставьте пустым, чтобы использовать домен по умолчанию";

pub(crate) struct Settings {
    default_url: String,
    url: Mutex<String>,
}

impl Settings {
    #[must_use]
    pub(crate) fn new(default_url: &str) -> Self {
        Self {
            default_url: default_url.to_owned(),
            url: Mutex::new(default_url.to_owned()),
        }
    }

    #[must_use]
    pub(crate) fn base_url(&self) -> String {
        self.url
            .lock()
            .map_or_else(|_| self.default_url.clone(), |url| url.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text)) = (position, value) else {
            return;
        };
        let sanitized = if text.trim().is_empty() {
            Some(self.default_url.clone())
        } else {
            http_url(&text).map(|parsed| parsed.origin().ascii_serialization())
        };
        if let Some(next) = sanitized
            && let Ok(mut guard) = self.url.lock()
        {
            *guard = next;
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(KEY.to_owned()),
            title: Some(TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.default_url.clone()),
            dialog_title: Some(TITLE.to_owned()),
            dialog_message: Some(DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_url_is_sanitized_and_blank_resets_it() {
        let settings = Settings::new("https://nude-moon.org");
        assert_eq!(settings.preferences().len(), 1);
        settings.set(
            0,
            PrefValue::Text("https://mirror.nude-moon.org/path?a=1".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.nude-moon.org");
        settings.set(0, PrefValue::Text("ftp://bad.example".to_owned()));
        assert_eq!(settings.base_url(), "https://mirror.nude-moon.org");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), "https://nude-moon.org");
    }
}
