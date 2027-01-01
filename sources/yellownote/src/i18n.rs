use std::collections::HashMap;

const BASE_LANGUAGE: &str = "en";
const AVAILABLE: [&str; 5] = ["en", "es", "ko", "zh-Hans", "zh-Hant"];

pub(crate) struct Intl {
    messages: HashMap<String, String>,
    base: HashMap<String, String>,
}

impl Intl {
    #[must_use]
    pub(crate) fn new(lang: &str) -> Self {
        let chosen = if AVAILABLE.contains(&lang) {
            lang
        } else {
            BASE_LANGUAGE
        };
        Self {
            messages: parse(bundle(chosen)),
            base: parse(bundle(BASE_LANGUAGE)),
        }
    }

    #[must_use]
    pub(crate) fn get(&self, key: &str) -> String {
        if let Some(message) = self.messages.get(key) {
            return message.clone();
        }
        if let Some(message) = self.base.get(key) {
            return message.clone();
        }
        format!("[{key}]")
    }
}

fn bundle(lang: &str) -> &'static str {
    match lang.replace('-', "_").to_lowercase().as_str() {
        "es" => include_str!("i18n/messages_es.properties"),
        "ko" => include_str!("i18n/messages_ko.properties"),
        "zh_hans" => include_str!("i18n/messages_zh_hans.properties"),
        "zh_hant" => include_str!("i18n/messages_zh_hant.properties"),
        _ => include_str!("i18n/messages_en.properties"),
    }
}

fn parse(source: &str) -> HashMap<String, String> {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            Some((key.trim().to_owned(), value.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_uses_its_own_messages() {
        let intl = Intl::new("es");
        assert_eq!(intl.get("filter.sort.title"), "Ordenar por");
    }

    #[test]
    fn a_missing_message_falls_back_to_english() {
        let intl = Intl::new("zh-Hant");
        assert_eq!(
            intl.get("filter.header.ignored-when-search"),
            "These filters will be ignored when text search is active!"
        );
    }

    #[test]
    fn an_unknown_key_is_bracketed() {
        let intl = Intl::new("en");
        assert_eq!(intl.get("no.such.key"), "[no.such.key]");
    }

    #[test]
    fn every_language_resolves_the_sort_title() {
        for lang in AVAILABLE {
            assert!(!Intl::new(lang).get("filter.sort.title").starts_with('['));
        }
    }
}
