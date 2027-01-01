use ext_common::api::{PrefValue, Preference, SourceError};

use crate::i18n::Intl;

pub(crate) const ALL_CONTENT_RATINGS: &[&str] = &["safe", "suggestive", "erotica", "pornographic"];

pub(crate) const TITLE_PREF_VAL_EXTENSION: &str = "extension";
pub(crate) const TITLE_PREF_VAL_ROMANIZED: &str = "romanized";
pub(crate) const TITLE_PREF_VAL_MAIN: &str = "main";

const COVER_QUALITY_PREF: &str = "thumbnailQuality";
const TRY_USING_FIRST_VOLUME_COVER_PREF: &str = "tryUsingFirstVolumeCover";
const DATA_SAVER_PREF: &str = "dataSaverV5";
const STANDARD_HTTPS_PORT_PREF: &str = "usePort443";
const TITLE_PREF: &str = "preferredTitle";
const INCLUDE_UNAVAILABLE_PREF: &str = "includeUnavailable";
const CONTENT_RATING_PREF: &str = "contentRatingLevel";
const CONTENT_RATING_PREF_DEFAULT: &str = "erotica";
const ORIGINAL_LANGUAGE_PREF: &str = "originalLanguage";
const BLOCKED_GROUPS_PREF: &str = "blockedGroups";
const BLOCKED_UPLOADER_PREF: &str = "blockedUploader";

#[derive(Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors MangaDex extension switch preferences"
)]
pub(crate) struct Prefs {
    pub cover_quality: String,
    pub try_using_first_volume_cover: bool,
    pub use_data_saver: bool,
    pub force_standard_https: bool,
    pub preferred_title: String,
    pub include_unavailable: bool,
    pub content_rating_level: String,
    pub original_languages: Vec<String>,
    pub blocked_groups: Option<String>,
    pub blocked_uploaders: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            cover_quality: String::new(),
            try_using_first_volume_cover: false,
            use_data_saver: false,
            force_standard_https: false,
            preferred_title: TITLE_PREF_VAL_EXTENSION.to_owned(),
            include_unavailable: false,
            content_rating_level: CONTENT_RATING_PREF_DEFAULT.to_owned(),
            original_languages: Vec::new(),
            blocked_groups: None,
            blocked_uploaders: None,
        }
    }
}

impl Prefs {
    #[must_use]
    pub(crate) fn content_ratings(&self) -> Vec<&'static str> {
        let count = ALL_CONTENT_RATINGS
            .iter()
            .position(|rating| *rating == self.content_rating_level)
            .map_or(0, |index| index + 1);
        ALL_CONTENT_RATINGS.iter().take(count).copied().collect()
    }

    #[must_use]
    pub(crate) fn expanded_original_languages(&self) -> Vec<String> {
        let mut out = self.original_languages.clone();
        if out.iter().any(|lang| lang == "zh") && !out.iter().any(|lang| lang == "zh-hk") {
            out.push("zh-hk".to_owned());
        }
        out
    }

    #[must_use]
    pub(crate) fn blocked_group_uuids(&self) -> Vec<String> {
        parse_uuid_list(self.blocked_groups.as_deref())
    }

    #[must_use]
    pub(crate) fn blocked_uploader_uuids(&self) -> Vec<String> {
        parse_uuid_list(self.blocked_uploaders.as_deref())
    }

    #[must_use]
    pub(crate) fn to_preferences(&self, dex_lang: &str, intl: &Intl) -> Vec<Preference> {
        vec![
            list_pref(
                &format!("{COVER_QUALITY_PREF}_{dex_lang}"),
                intl.get("cover_quality"),
                &self.cover_quality,
                "",
                vec![
                    intl.get("cover_quality_original"),
                    intl.get("cover_quality_medium"),
                    intl.get("cover_quality_low"),
                ],
                vec![String::new(), ".512.jpg".to_owned(), ".256.jpg".to_owned()],
            ),
            switch_pref(
                &format!("{TRY_USING_FIRST_VOLUME_COVER_PREF}_{dex_lang}"),
                intl,
                "try_using_first_volume_cover",
                self.try_using_first_volume_cover,
            ),
            switch_pref(
                &format!("{DATA_SAVER_PREF}_{dex_lang}"),
                intl,
                "data_saver",
                self.use_data_saver,
            ),
            switch_pref(
                &format!("{STANDARD_HTTPS_PORT_PREF}_{dex_lang}"),
                intl,
                "standard_https_port",
                self.force_standard_https,
            ),
            list_pref(
                &format!("{TITLE_PREF}_{dex_lang}"),
                intl.get("preferred_title"),
                &self.preferred_title,
                TITLE_PREF_VAL_EXTENSION,
                vec![
                    intl.get("preferred_title_extension"),
                    intl.get("preferred_title_romanized"),
                    intl.get("preferred_title_main"),
                ],
                vec![
                    TITLE_PREF_VAL_EXTENSION.to_owned(),
                    TITLE_PREF_VAL_ROMANIZED.to_owned(),
                    TITLE_PREF_VAL_MAIN.to_owned(),
                ],
            ),
            switch_pref(
                &format!("{INCLUDE_UNAVAILABLE_PREF}_{dex_lang}"),
                intl,
                "include_unavailable",
                self.include_unavailable,
            ),
            content_rating_pref(dex_lang, intl, &self.content_rating_level),
            original_languages_pref(dex_lang, intl, &self.original_languages),
            edit_text_pref(
                &format!("{BLOCKED_GROUPS_PREF}_{dex_lang}"),
                intl,
                "block_group_by_uuid",
                self.blocked_groups.clone(),
            ),
            edit_text_pref(
                &format!("{BLOCKED_UPLOADER_PREF}_{dex_lang}"),
                intl,
                "block_uploader_by_uuid",
                self.blocked_uploaders.clone(),
            ),
        ]
    }

    pub(crate) fn apply(&mut self, position: usize, value: PrefValue) -> Result<(), SourceError> {
        match (position, value) {
            (0, PrefValue::Text(val)) => self.cover_quality = val,
            (1, PrefValue::Bool(val)) => self.try_using_first_volume_cover = val,
            (2, PrefValue::Bool(val)) => self.use_data_saver = val,
            (3, PrefValue::Bool(val)) => self.force_standard_https = val,
            (4, PrefValue::Text(val)) => self.preferred_title = val,
            (5, PrefValue::Bool(val)) => self.include_unavailable = val,
            (6, PrefValue::Text(val)) => self.content_rating_level = val,
            (7, PrefValue::Multi(val)) => self.original_languages = val,
            (8, PrefValue::Text(val)) => self.blocked_groups = Some(val),
            (9, PrefValue::Text(val)) => self.blocked_uploaders = Some(val),
            _ => {
                return Err(SourceError::Other(format!(
                    "invalid preference position {position}"
                )));
            }
        }
        Ok(())
    }
}

fn parse_uuid_list(raw: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw.unwrap_or_default().split(',') {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn content_rating_pref(dex_lang: &str, intl: &Intl, current: &str) -> Preference {
    list_pref(
        &format!("{CONTENT_RATING_PREF}_{dex_lang}"),
        intl.get("standard_content_rating"),
        current,
        CONTENT_RATING_PREF_DEFAULT,
        ALL_CONTENT_RATINGS
            .iter()
            .map(|rating| {
                let label = intl.get(&format!("content_rating_{rating}"));
                intl.format_str("content_rating_up_to", &label)
            })
            .collect(),
        ALL_CONTENT_RATINGS
            .iter()
            .map(|rating| (*rating).to_owned())
            .collect(),
    )
}

fn original_languages_pref(dex_lang: &str, intl: &Intl, current: &[String]) -> Preference {
    Preference::MultiSelectListPreference {
        key: Some(format!("{ORIGINAL_LANGUAGE_PREF}_{dex_lang}")),
        title: Some(intl.get("filter_original_languages")),
        summary: Some(intl.get("filter_original_languages_summary")),
        visible: true,
        enabled: true,
        current_value: Some(current.to_vec()),
        default: Some(Vec::new()),
        dialog_title: None,
        dialog_message: None,
        entries: ["ja", "zh", "ko"]
            .iter()
            .map(|code| intl.language_display_name(code))
            .collect(),
        entry_values: vec!["ja".to_owned(), "zh".to_owned(), "ko".to_owned()],
    }
}

fn list_pref(
    key: &str,
    title: String,
    current: &str,
    default: &str,
    entries: Vec<String>,
    entry_values: Vec<String>,
) -> Preference {
    Preference::ListPreference {
        key: Some(key.to_owned()),
        title: Some(title),
        summary: Some("%s".to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some(default.to_owned()),
        entries,
        entry_values,
    }
}

fn switch_pref(key: &str, intl: &Intl, name: &str, current: bool) -> Preference {
    Preference::SwitchPreference {
        key: Some(key.to_owned()),
        title: Some(intl.get(name)),
        summary: Some(intl.get(&format!("{name}_summary"))),
        visible: true,
        enabled: true,
        current_value: Some(current),
        default: false,
    }
}

fn edit_text_pref(key: &str, intl: &Intl, name: &str, current: Option<String>) -> Preference {
    Preference::EditTextPreference {
        key: Some(key.to_owned()),
        title: Some(intl.get(name)),
        summary: Some(intl.get(&format!("{name}_summary"))),
        visible: true,
        enabled: true,
        current_value: current.clone(),
        default: None,
        dialog_title: None,
        dialog_message: None,
        text: current,
    }
}
