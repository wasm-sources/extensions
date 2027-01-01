use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

pub(crate) const PREF_KEY: &str = "overrideBaseUrl";
const TITLE: &str = "Tên miền tự chọn";
const DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";

pub(crate) struct Settings {
    default_base_url: String,
    custom_base_url: Mutex<String>,
}

impl Settings {
    pub(crate) fn new(default_base_url: &str) -> Self {
        Self {
            default_base_url: default_base_url.to_owned(),
            custom_base_url: Mutex::new(default_base_url.to_owned()),
        }
    }

    pub(crate) fn base_url(&self) -> String {
        self.custom_base_url
            .lock()
            .map_or_else(|_| self.default_base_url.clone(), |url| url.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let (0, PrefValue::Text(text)) = (position, value) else {
            return;
        };
        let sanitized = if text.trim().is_empty() {
            Some(self.default_base_url.clone())
        } else {
            http_url(&text).map(|parsed| parsed.origin().ascii_serialization())
        };
        if let Some(next) = sanitized
            && let Ok(mut guard) = self.custom_base_url.lock()
        {
            *guard = next;
        }
    }

    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_KEY.to_owned()),
            title: Some(TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.default_base_url.clone()),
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
    fn blank_text_restores_the_default_url() {
        let settings = Settings::new("https://truyen18.co");
        assert_eq!(settings.base_url(), "https://truyen18.co");
        settings.set(
            0,
            PrefValue::Text("https://truyen18.co.vn/manga".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://truyen18.co.vn");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), "https://truyen18.co");
        settings.set(0, PrefValue::Text("ftp://nope".to_owned()));
        assert_eq!(settings.base_url(), "https://truyen18.co");
    }
}
