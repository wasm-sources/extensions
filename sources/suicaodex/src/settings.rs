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

#[must_use]
pub(crate) fn api_url(base_url: &str) -> String {
    let Ok(parsed) = Url::parse(base_url) else {
        return "https://redive.invalid".to_owned();
    };
    format!("https://redive.{}", parsed.host_str().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_host_is_the_redive_subdomain() {
        assert_eq!(
            api_url("https://suicaodex.com"),
            "https://redive.suicaodex.com"
        );
        assert_eq!(
            api_url("https://mirror.example.org/x"),
            "https://redive.mirror.example.org"
        );
    }

    #[test]
    fn a_typed_url_replaces_the_base_and_resets_when_blank() {
        let settings = Settings::new("https://suicaodex.com");
        settings.set(0, PrefValue::Text("https://b.example:8443/a".to_owned()));
        assert_eq!(settings.base_url(), "https://b.example:8443");
        assert_eq!(api_url(&settings.base_url()), "https://redive.b.example");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), "https://suicaodex.com");
    }
}
