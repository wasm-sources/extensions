use std::collections::HashMap;

const MESSAGES_EN: &str = include_str!("../assets/i18n/messages_en.properties");
const MESSAGES_ES: &str = include_str!("../assets/i18n/messages_es.properties");
const MESSAGES_PT_BR: &str = include_str!("../assets/i18n/messages_pt_br.properties");
const MESSAGES_RU: &str = include_str!("../assets/i18n/messages_ru.properties");

pub(crate) struct Intl {
    chosen_language: String,
    base: HashMap<&'static str, &'static str>,
    bundle: HashMap<&'static str, &'static str>,
}

impl Intl {
    #[must_use]
    pub(crate) fn new(lang: &str) -> Self {
        let chosen = match lang {
            "en" | "pt-BR" | "pt" | "es" | "es-419" | "ru" => lang,
            _ => "en",
        };
        let base = parse_properties(MESSAGES_EN);
        let bundle = match chosen {
            "es" | "es-419" => parse_properties(MESSAGES_ES),
            "pt-BR" | "pt" => parse_properties(MESSAGES_PT_BR),
            "ru" => parse_properties(MESSAGES_RU),
            _ => HashMap::new(),
        };
        Self {
            chosen_language: chosen.to_owned(),
            base,
            bundle,
        }
    }

    #[must_use]
    pub(crate) fn is_english(&self) -> bool {
        self.chosen_language == "en"
    }

    #[must_use]
    pub(crate) fn get(&self, key: &str) -> String {
        self.bundle
            .get(key)
            .or_else(|| self.base.get(key))
            .map_or_else(|| format!("[{key}]"), |value| (*value).to_owned())
    }

    #[must_use]
    pub(crate) fn format_str(&self, key: &str, arg: &str) -> String {
        self.get(key).replacen("%s", arg, 1)
    }

    #[must_use]
    pub(crate) fn format_int(&self, key: &str, arg: u16) -> String {
        self.get(key).replacen("%d", &arg.to_string(), 1)
    }

    #[must_use]
    pub(crate) fn language_display_name(&self, code: &str) -> String {
        language_display_name(code, &self.chosen_language)
    }
}

fn parse_properties(content: &'static str) -> HashMap<&'static str, &'static str> {
    content
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                return None;
            }
            let (key, value) = trimmed.split_once('=')?;
            Some((key.trim(), value.trim()))
        })
        .collect()
}

#[must_use]
pub(crate) fn language_display_name(code: &str, locale: &str) -> String {
    let base_code = code.split('-').next().unwrap_or(code);
    let localized = match locale {
        "es" | "es-419" => match base_code {
            "ja" => Some("Japonés"),
            "zh" => Some("Chino"),
            "ko" => Some("Coreano"),
            "en" => Some("Inglés"),
            "fr" => Some("Francés"),
            "es" => Some("Español"),
            "pt" => Some("Portugués"),
            "de" => Some("Alemán"),
            "ru" => Some("Ruso"),
            _ => None,
        },
        "pt" | "pt-BR" => match base_code {
            "ja" => Some("Japonês"),
            "zh" => Some("Chinês"),
            "ko" => Some("Coreano"),
            "en" => Some("Inglês"),
            "fr" => Some("Francês"),
            "es" => Some("Espanhol"),
            "pt" => Some("Português"),
            "de" => Some("Alemão"),
            "ru" => Some("Russo"),
            _ => None,
        },
        "ru" => match base_code {
            "ja" => Some("Японский"),
            "zh" => Some("Китайский"),
            "ko" => Some("Корейский"),
            "en" => Some("Английский"),
            "fr" => Some("Французский"),
            "es" => Some("Испанский"),
            "pt" => Some("Португальский"),
            "de" => Some("Немецкий"),
            "ru" => Some("Русский"),
            _ => None,
        },
        _ => None,
    };
    if let Some(name) = localized {
        return name.to_owned();
    }
    english_language_name(code, base_code)
}

fn english_language_name(code: &str, base_code: &str) -> String {
    match code {
        "zh-hk" | "zh-Hant" => return "Chinese (Hong Kong SAR China)".to_owned(),
        "zh-Hans" => return "Chinese (Simplified)".to_owned(),
        "pt-br" | "pt-BR" => return "Portuguese (Brazil)".to_owned(),
        "es-la" | "es-419" => return "Spanish (Latin America)".to_owned(),
        _ => {}
    }
    match base_code {
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        "en" => "English",
        "fr" => "French",
        "es" => "Spanish",
        "pt" => "Portuguese",
        "de" => "German",
        "it" => "Italian",
        "ru" => "Russian",
        "id" => "Indonesian",
        "vi" => "Vietnamese",
        "th" => "Thai",
        "ar" => "Arabic",
        "pl" => "Polish",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "ms" => "Malay",
        "fil" | "tl" => "Filipino",
        "nl" => "Dutch",
        "sv" => "Swedish",
        "fi" => "Finnish",
        "da" => "Danish",
        "no" => "Norwegian",
        "cs" => "Czech",
        "hu" => "Hungarian",
        "ro" => "Romanian",
        "bg" => "Bulgarian",
        "el" => "Greek",
        "he" => "Hebrew",
        "hi" => "Hindi",
        "fa" => "Persian",
        "mn" => "Mongolian",
        "my" => "Burmese",
        "bn" => "Bengali",
        "ca" => "Catalan",
        "hr" => "Croatian",
        "sk" => "Slovak",
        "sr" => "Serbian",
        "lt" => "Lithuanian",
        "et" => "Estonian",
        "la" => "Latin",
        "eo" => "Esperanto",
        "af" => "Afrikaans",
        "sq" => "Albanian",
        "az" => "Azerbaijani",
        "eu" => "Basque",
        "be" => "Belarusian",
        "ka" => "Georgian",
        "ga" => "Irish",
        "jv" => "Javanese",
        "kk" => "Kazakh",
        "ne" => "Nepali",
        "ta" => "Tamil",
        "te" => "Telugu",
        "ur" => "Urdu",
        "uz" => "Uzbek",
        "cv" => "Chuvash",
        other => return other.to_owned(),
    }
    .to_owned()
}
