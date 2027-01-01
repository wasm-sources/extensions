use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};
use url::Url;

pub(crate) const PREF_BASE_URL: &str = "overrideBaseUrl";
pub(crate) const PREF_LANGUAGE: &str = "DesuTitleLanguage";
pub(crate) const DEFAULT_LANGUAGE: &str = "eng";

pub(crate) struct Settings {
    default_base_url: String,
    base_url: Mutex<String>,
    language: Mutex<String>,
}

impl Settings {
    #[must_use]
    pub(crate) fn new(default_base_url: &str) -> Self {
        Self {
            default_base_url: default_base_url.to_owned(),
            base_url: Mutex::new(default_base_url.to_owned()),
            language: Mutex::new(DEFAULT_LANGUAGE.to_owned()),
        }
    }

    #[must_use]
    pub(crate) fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| self.default_base_url.clone(), |url| url.clone())
    }

    #[must_use]
    pub(crate) fn language(&self) -> String {
        self.language
            .lock()
            .map_or_else(|_| DEFAULT_LANGUAGE.to_owned(), |value| value.clone())
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let PrefValue::Text(text) = value else {
            return;
        };
        match position {
            0 => {
                let sanitized = if text.trim().is_empty() {
                    Some(self.default_base_url.clone())
                } else {
                    http_url(&text).map(|parsed| origin(&parsed))
                };
                if let Some(next) = sanitized
                    && let Ok(mut url) = self.base_url.lock()
                {
                    *url = next;
                }
            }
            1 => {
                if let Ok(mut language) = self.language.lock() {
                    *language = text;
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![
            Preference::EditTextPreference {
                key: Some(PREF_BASE_URL.to_owned()),
                title: Some("Домен".to_owned()),
                summary: Some(current.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current),
                default: Some(self.default_base_url.clone()),
                dialog_title: Some("Домен".to_owned()),
                dialog_message: Some(
                    "Оставьте пустым, чтобы использовать домен по умолчанию".to_owned(),
                ),
                text: None,
            },
            Preference::ListPreference {
                key: Some(PREF_LANGUAGE.to_owned()),
                title: Some("Выбор языка на обложке".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.language()),
                default: Some(DEFAULT_LANGUAGE.to_owned()),
                entries: vec!["Английский".to_owned(), "Русский".to_owned()],
                entry_values: vec!["eng".to_owned(), "rus".to_owned()],
            },
        ]
    }
}

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn origin(url: &Url) -> String {
    let scheme = url.scheme();
    let host = url.host_str().unwrap_or_default();
    let port = url.port();
    let default_port = if scheme == "https" { 443 } else { 80 };
    match port {
        Some(port) if port != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_the_custom_url_to_an_origin() {
        let settings = Settings::new("https://desu.uno");
        settings.set(
            0,
            PrefValue::Text("https://mirror.example:8443/manga/a".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.example:8443");
        settings.set(
            0,
            PrefValue::Text("https://mirror.example:443/x".to_owned()),
        );
        assert_eq!(settings.base_url(), "https://mirror.example");
    }

    #[test]
    fn keeps_the_default_when_blank_or_invalid() {
        let settings = Settings::new("https://desu.uno");
        settings.set(0, PrefValue::Text("nope".to_owned()));
        assert_eq!(settings.base_url(), "https://desu.uno");
        settings.set(0, PrefValue::Text("  ".to_owned()));
        assert_eq!(settings.base_url(), "https://desu.uno");
    }
}
