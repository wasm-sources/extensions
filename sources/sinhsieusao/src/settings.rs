use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

const KEY: &str = "overrideBaseUrl";
const TITLE: &str = "Tên miền tự chọn";
const DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";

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
    let parsed = Url::parse(value.trim()).ok()?;
    matches!(parsed.scheme(), "http" | "https").then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_a_typed_url_and_resets_it_when_blank() {
        let settings = Settings::new("https://example.org");
        assert_eq!(settings.base_url(), "https://example.org");
        settings.set(
            0,
            PrefValue::Text("https://mirror.example.org:443/a/b?c".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.example.org");
        settings.set(0, PrefValue::Text("ftp://nope.example".to_owned()));
        assert_eq!(settings.base_url(), "https://mirror.example.org");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), "https://example.org");
    }

    #[test]
    fn keeps_a_custom_port_and_ignores_other_positions() {
        let settings = Settings::new("https://example.org");
        settings.set(1, PrefValue::Text("https://ignored.example".to_owned()));
        assert_eq!(settings.base_url(), "https://example.org");
        settings.set(0, PrefValue::Text("http://example.org:8080/x".to_owned()));
        assert_eq!(settings.base_url(), "http://example.org:8080");
    }

    #[test]
    fn exposes_one_edit_text_preference() {
        let preferences = Settings::new("https://example.org").preferences();
        assert_eq!(preferences.len(), 1);
        let Preference::EditTextPreference {
            key,
            summary,
            default,
            ..
        } = preferences.first().unwrap()
        else {
            panic!("expected EditTextPreference")
        };
        assert_eq!(key.as_deref(), Some("overrideBaseUrl"));
        assert_eq!(summary.as_deref(), Some("https://example.org"));
        assert_eq!(default.as_deref(), Some("https://example.org"));
    }
}
