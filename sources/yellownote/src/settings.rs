use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

use crate::i18n::Intl;

pub(crate) const BASE_URL_KEY: &str = "overrideBaseUrl";
pub(crate) const QUALITY_KEY: &str = "XChina::IMAGE_QUALITY";
pub(crate) const QUALITY_DEFAULT: &str = "original";
pub(crate) const QUALITY_ENTRIES: [&str; 2] = ["原图(JPG)", "高清(WebP)"];
pub(crate) const QUALITY_VALUES: [&str; 2] = ["original", "webp_hd"];

pub(crate) struct Settings {
    default_base_url: String,
    custom_base_url: Mutex<String>,
    quality: Mutex<String>,
    custom_url_strings: (&'static str, &'static str),
}

impl Settings {
    #[must_use]
    pub(crate) fn new(
        default_base_url: &str,
        custom_url_strings: (&'static str, &'static str),
    ) -> Self {
        Self {
            default_base_url: default_base_url.to_owned(),
            custom_base_url: Mutex::new(default_base_url.to_owned()),
            quality: Mutex::new(QUALITY_DEFAULT.to_owned()),
            custom_url_strings,
        }
    }

    #[must_use]
    pub(crate) fn base_url(&self) -> String {
        self.custom_base_url
            .lock()
            .map_or_else(|_| self.default_base_url.clone(), |url| url.clone())
    }

    #[must_use]
    pub(crate) fn quality(&self) -> String {
        self.quality
            .lock()
            .map_or_else(|_| QUALITY_DEFAULT.to_owned(), |quality| quality.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        match (position, value) {
            (0, PrefValue::Text(text)) => {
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
            (1, PrefValue::Text(text)) => {
                if QUALITY_VALUES.contains(&text.as_str())
                    && let Ok(mut guard) = self.quality.lock()
                {
                    *guard = text;
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self, intl: &Intl) -> Vec<Preference> {
        let base_url = self.base_url();
        vec![
            Preference::EditTextPreference {
                key: Some(BASE_URL_KEY.to_owned()),
                title: Some(self.custom_url_strings.0.to_owned()),
                summary: Some(base_url.clone()),
                visible: true,
                enabled: true,
                current_value: Some(base_url),
                default: Some(self.default_base_url.clone()),
                dialog_title: Some(self.custom_url_strings.0.to_owned()),
                dialog_message: Some(self.custom_url_strings.1.to_owned()),
                text: None,
            },
            Preference::ListPreference {
                key: Some(QUALITY_KEY.to_owned()),
                title: Some(intl.get("config.image_quality.title")),
                summary: Some(intl.get("config.image_quality.summary")),
                visible: true,
                enabled: true,
                current_value: Some(self.quality()),
                default: Some(QUALITY_DEFAULT.to_owned()),
                entries: QUALITY_ENTRIES
                    .iter()
                    .map(|entry| (*entry).to_owned())
                    .collect(),
                entry_values: QUALITY_VALUES
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            },
        ]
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
    fn a_typed_url_keeps_only_its_origin() {
        let settings = Settings::new("https://en.xchina.co", ("Custom Base URL", "Leave blank"));
        settings.set(0, PrefValue::Text("https://xchina.co/photos".to_owned()));
        assert_eq!(settings.base_url(), "https://xchina.co");
    }

    #[test]
    fn a_blank_url_restores_the_default() {
        let settings = Settings::new("https://en.xchina.co", ("Custom Base URL", "Leave blank"));
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), "https://en.xchina.co");
    }

    #[test]
    fn the_quality_only_accepts_its_own_values() {
        let settings = Settings::new("https://en.xchina.co", ("Custom Base URL", "Leave blank"));
        settings.set(1, PrefValue::Text("webp_hd".to_owned()));
        assert_eq!(settings.quality(), "webp_hd");
        settings.set(1, PrefValue::Text("bogus".to_owned()));
        assert_eq!(settings.quality(), "webp_hd");
    }
}
