use ext_common::api::{PrefValue, Preference};
use url::Url;

use crate::sites::{Quirk, Site};

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent persisted source preferences"
)]
pub(crate) struct Settings {
    pub(crate) base_url: String,
    mirror: usize,
    pub(crate) hide_premium: bool,
    pub(crate) show_locked: bool,
    pub(crate) show_mature: bool,
    pub(crate) deduplicate: bool,
    pub(crate) title_cleanup: bool,
    pub(crate) title_pattern: String,
    pub(crate) skip_title_cleanup_in_lists: bool,
    pub(crate) image_quality: String,
}

impl Settings {
    pub(crate) fn new(site: &Site) -> Self {
        Self {
            base_url: site.base_url.clone(),
            mirror: 0,
            hide_premium: true,
            show_locked: false,
            show_mature: false,
            deduplicate: false,
            title_cleanup: false,
            title_pattern: String::new(),
            skip_title_cleanup_in_lists: false,
            image_quality: "all".to_owned(),
        }
    }

    pub(crate) fn preferences(&self, site: &Site) -> Vec<Preference> {
        let mut preferences = Vec::new();
        if site.custom_base_url {
            preferences.push(self.custom_url_preference(site));
        }
        if site.mirrors.len() > 1 {
            preferences.push(self.mirror_preference(site));
        }
        if site.quirks.contains(&Quirk::PremiumChapterPreference) {
            preferences.push(Preference::SwitchPreference {
                key: Some("hide_premium_chapters".to_owned()),
                title: Some("Hide premium chapters".to_owned()),
                summary: Some("Restart the app to apply changes".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.hide_premium),
                default: true,
            });
        }
        self.append_site_preferences(site, &mut preferences);
        preferences
    }

    pub(crate) fn set(&mut self, site: &Site, position: usize, value: PrefValue) {
        match (position, value) {
            (0, PrefValue::Text(value)) if site.custom_base_url => {
                if value.trim().is_empty() {
                    self.base_url.clone_from(&site.base_url);
                } else if let Ok(url) = Url::parse(value.trim())
                    && matches!(url.scheme(), "http" | "https")
                {
                    self.base_url = url.origin().ascii_serialization();
                }
            }
            (0, PrefValue::Text(value)) if site.mirrors.len() > 1 => {
                self.mirror = value
                    .parse::<usize>()
                    .unwrap_or(0)
                    .min(site.mirrors.len() - 1);
                if let Some(mirror) = site.mirrors.get(self.mirror) {
                    self.base_url.clone_from(mirror);
                }
            }
            (position, PrefValue::Bool(value))
                if position == usize::from(site.custom_base_url || site.mirrors.len() > 1)
                    && site.quirks.contains(&Quirk::PremiumChapterPreference) =>
            {
                self.hide_premium = value;
            }
            (position, value) => self.set_site_preference(site, position, value),
        }
    }

    fn custom_url_preference(&self, site: &Site) -> Preference {
        let (title, dialog) = match site.lang.as_str() {
            "ar" => (
                "عنوان أساسي مخصص",
                "اترك الحقل فارغًا لاستخدام العنوان الافتراضي",
            ),
            "es" => (
                "URL base personalizada",
                "Dejar en blanco para usar la predeterminada",
            ),
            "pt-BR" => (
                "URL base personalizada",
                "Deixe em branco para usar a URL padrão",
            ),
            "uk" => (
                "Домен",
                "Залиште пустим, щоб завантажити домен за замовчуванням",
            ),
            "vi" => ("Tên miền tự chọn", "Bỏ trống để sử dụng giá trị mặc định"),
            "zh" => ("自定义基础 URL", "留空则使用默认 URL"),
            _ => ("Custom Base URL", "Leave blank to use the default URL."),
        };
        Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some(title.to_owned()),
            summary: Some(self.base_url.clone()),
            visible: true,
            enabled: true,
            current_value: Some(self.base_url.clone()),
            default: Some(site.base_url.clone()),
            dialog_title: Some(title.to_owned()),
            dialog_message: Some(dialog.to_owned()),
            text: None,
        }
    }

    fn mirror_preference(&self, site: &Site) -> Preference {
        let title = match site.lang.as_str() {
            "ar" => "الخادم البديل المفضل",
            "es" => "Dominio preferido",
            "pt-BR" => "Domínio preferido",
            _ => "Preferred Mirror",
        };
        Preference::ListPreference {
            key: Some("preferred_mirror".to_owned()),
            title: Some(title.to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.mirror.to_string()),
            default: Some("0".to_owned()),
            entries: site
                .mirrors
                .iter()
                .map(|value| {
                    Url::parse(value)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_owned))
                        .unwrap_or_else(|| value.clone())
                })
                .collect(),
            entry_values: (0..site.mirrors.len())
                .map(|index| index.to_string())
                .collect(),
        }
    }
}
pub(crate) fn has_site_settings(site: &Site) -> bool {
    [
        Quirk::PremiumChapterPreference,
        Quirk::VipEarlyAccess,
        Quirk::MatureCookie,
        Quirk::DeduplicateChapterPreference,
        Quirk::ImageQualityPreference,
    ]
    .into_iter()
    .any(|quirk| site.has(quirk))
}

fn check_preference(
    key: &str,
    title: &str,
    summary: &str,
    value: bool,
    visible: bool,
) -> Preference {
    Preference::CheckBoxPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible,
        enabled: true,
        current_value: Some(value),
        default: false,
    }
}

fn switch_preference(key: &str, title: &str, summary: &str, value: bool) -> Preference {
    Preference::SwitchPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(value),
        default: false,
    }
}

impl Settings {
    fn append_site_preferences(&self, site: &Site, prefs: &mut Vec<Preference>) {
        if site.has(Quirk::VipEarlyAccess) {
            prefs.push(switch_preference(
                "pref_show_locked_chapters",
                "Show VIP early access chapters",
                "Listed with \u{1f512}. Reading them needs a VIP account logged in via WebView.",
                self.show_locked,
            ));
        }
        if site.has(Quirk::MatureCookie) {
            prefs.push(switch_preference(
                "pref_show_mature",
                "Show mature content",
                "Show adult titles when browsing and searching",
                self.show_mature,
            ));
        }
        if site.has(Quirk::DeduplicateChapterPreference) {
            prefs.push(switch_preference(
                "pref_deduplicate_chapters",
                "Deduplicate chapters",
                "Hide SPOILER previews, RAW uploads and repeated uploads of a chapter",
                self.deduplicate,
            ));
        }
        if !site.has(Quirk::ImageQualityPreference) {
            return;
        }
        prefs.push(check_preference("REMOVE_TITLE_VERSION", "Remove version information from entry titles", "This removes version tags like \u{201c}(Official)\u{201d} or \u{201c}(Doujinshi)\u{201d} from entry titles and helps identify duplicate entries in your library. To update existing entries, remove them from your library (unfavorite) and refresh manually. You might also want to clear the database in advanced settings.", self.title_cleanup, true));
        prefs.push(Preference::EditTextPreference {
            key: Some(format!("REMOVE_TITLE_CUSTOM_{}", site.lang)),
            title: Some("Custom regex to be removed from title".to_owned()),
            summary: Some(self.title_pattern.clone()),
            visible: true,
            enabled: true,
            current_value: Some(self.title_pattern.clone()),
            default: Some(String::new()),
            dialog_title: None,
            dialog_message: None,
            text: None,
        });
        prefs.push(check_preference("NO_REMOVE_TITLE_BROWSING", "Don't apply title cleaning in browsing/search results", "Don't apply the 2 options above when browsing or searching for manga, but still apply them in manga details.", self.skip_title_cleanup_in_lists, self.title_cleanup || !self.title_pattern.is_empty()));
        prefs.push(Preference::ListPreference {
            key: Some("IMG_RES".to_owned()),
            title: Some("Image quality".to_owned()),
            summary: Some("%s\nRefresh entry to update the chapter list.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.image_quality.clone()),
            default: Some("all".to_owned()),
            entries: ["All", "High quality", "Full quality"]
                .map(str::to_owned)
                .to_vec(),
            entry_values: ["all", "high", "full"].map(str::to_owned).to_vec(),
        });
    }

    fn set_site_preference(&mut self, site: &Site, position: usize, value: PrefValue) {
        match (position, value) {
            (0, PrefValue::Bool(value)) if site.has(Quirk::VipEarlyAccess) => {
                self.show_locked = value;
            }
            (0, PrefValue::Bool(value)) if site.has(Quirk::MatureCookie) => {
                self.show_mature = value;
            }
            (0, PrefValue::Bool(value)) if site.has(Quirk::DeduplicateChapterPreference) => {
                self.deduplicate = value;
            }
            (0, PrefValue::Bool(value)) if site.has(Quirk::ImageQualityPreference) => {
                self.title_cleanup = value;
            }
            (1, PrefValue::Text(value))
                if site.has(Quirk::ImageQualityPreference) && regex::Regex::new(&value).is_ok() =>
            {
                self.title_pattern = value;
            }
            (2, PrefValue::Bool(value)) if site.has(Quirk::ImageQualityPreference) => {
                self.skip_title_cleanup_in_lists = value;
            }
            (3, PrefValue::Text(value))
                if site.has(Quirk::ImageQualityPreference)
                    && matches!(value.as_str(), "all" | "high" | "full") =>
            {
                self.image_quality = value;
            }
            _ => {}
        }
    }
}

static TITLE_VERSION: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
    let tag = r"[([{][^)\]}]*[)\]}]|«[^»]*»|〘[^〙]*〙|「[^」]*」|『[^』]*』|≪[^≫]*≫|﹛[^﹜]*﹜|〖[^〖〗]*〗|𖤍.+?𖤍|《[^》]*》|⌜.+?⌝|⟨[^⟩]*⟩";
    regex::Regex::new(&format!(
        r"(?i)^(?:\s*(?:{tag})\s*)+|(?:\s*(?:{tag}|/\s*Official)\s*)+$"
    ))
    .ok()
});

static CHAPTER_VARIANT: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"\b(?:SPOILER|RAW)\b").ok());

impl Settings {
    pub(crate) fn clean_title(
        &self,
        manga: &mut ext_common::api::SManga,
        site: &Site,
        listing: bool,
    ) {
        if !site.has(Quirk::ImageQualityPreference) || (listing && self.skip_title_cleanup_in_lists)
        {
            return;
        }
        if let Some(title) = &mut manga.title {
            if !self.title_pattern.is_empty()
                && let Ok(pattern) = regex::Regex::new(&self.title_pattern)
            {
                *title = pattern.replace_all(title, "").into_owned();
            }
            if self.title_cleanup
                && let Some(pattern) = TITLE_VERSION.as_ref()
            {
                *title = pattern.replace_all(title, "").into_owned();
            }
            *title = title.trim().to_owned();
        }
    }

    pub(crate) fn filter_chapters(
        &self,
        chapters: &mut Vec<ext_common::api::SChapter>,
        site: &Site,
    ) {
        if self.deduplicate && site.has(Quirk::DeduplicateChapterPreference) {
            let mut names = std::collections::HashSet::new();
            chapters.retain(|chapter| {
                !CHAPTER_VARIANT
                    .as_ref()
                    .is_some_and(|pattern| pattern.is_match(&chapter.name))
                    && names.insert(chapter.name.clone())
            });
        }
        if site.has(Quirk::ImageQualityPreference) {
            let exclude = match self.image_quality.as_str() {
                "high" => "/v2-full-quality",
                "full" => "/v1-high-quality",
                _ => return,
            };
            chapters.retain(|chapter| !chapter.url.contains(exclude));
        }
    }
}
