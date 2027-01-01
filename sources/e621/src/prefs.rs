use std::sync::LazyLock;

use ext_common::api::Preference;
use regex::Regex;

pub(crate) const FULL_RESOLUTION: &str = "first_end";
pub(crate) const BETTER_DETAILS: &str = "better_details";
pub(crate) const SPLIT_CHAPTERS: &str = "split_chapters2";
pub(crate) const USERNAME: &str = "username";
pub(crate) const API_KEY: &str = "api_key";
pub(crate) const ACCOUNT_BLOCKED_TAGS: &str = "account_blacklist";
pub(crate) const TAG_MODE_ENABLE: &str = "tag_mode_enable";
pub(crate) const POPULAR_MODE: &str = "popular_mode";
pub(crate) const BLOCKED_TAGS: &str = "blacklist";
pub(crate) const REQUIRED_TAGS: &str = "whitelist";
pub(crate) const SCORE_THRESH: &str = "score_thresh";
pub(crate) const CATEGORY: &str = "category_filter";

pub(crate) const DEFAULT_BLOCKED_TAGS: &str = "( gore necrophilia ) ( gore sex ) mutilation snuff torture gore_focus character_prepared_as_food castration feces urine diaper fart burp_cloud";
pub(crate) const DEFAULT_REQUIRED_TAGS: &str = "score:>10";
pub(crate) const DEFAULT_POPULAR_MODE: &str = "order:score date:year";
pub(crate) const DEFAULT_SCORE_THRESH: &str = "20";
pub(crate) const DEFAULT_CATEGORY: &str = "series";
pub(crate) const DEFAULT_SPLIT_CHAPTERS: &str = "chapters";

static TAG_TOKEN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\([^)]*\)|\S+").ok());
static WHITESPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

fn normalize(raw: &str) -> String {
    match WHITESPACE_RE.as_ref() {
        Some(regex) => regex.replace_all(raw.trim(), " ").into_owned(),
        None => raw.trim().to_owned(),
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "the field set mirrors the extension's switch preferences"
)]
#[derive(Debug, Clone)]
pub(crate) struct Prefs {
    pub full_resolution: bool,
    pub better_details: bool,
    pub split_chapters: String,
    pub username: String,
    pub api_key: String,
    pub account_blocked_tags: bool,
    pub tag_mode_enable: bool,
    pub popular_mode: String,
    pub blocked_tags: String,
    pub required_tags: String,
    pub score_thresh: String,
    pub category: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            full_resolution: false,
            better_details: false,
            split_chapters: DEFAULT_SPLIT_CHAPTERS.to_owned(),
            username: String::new(),
            api_key: String::new(),
            account_blocked_tags: false,
            tag_mode_enable: true,
            popular_mode: DEFAULT_POPULAR_MODE.to_owned(),
            blocked_tags: DEFAULT_BLOCKED_TAGS.to_owned(),
            required_tags: DEFAULT_REQUIRED_TAGS.to_owned(),
            score_thresh: DEFAULT_SCORE_THRESH.to_owned(),
            category: DEFAULT_CATEGORY.to_owned(),
        }
    }
}

impl Prefs {
    #[must_use]
    pub(crate) fn search_mode(&self) -> &'static str {
        if self.tag_mode_enable {
            "tags"
        } else {
            "pools"
        }
    }

    #[must_use]
    pub(crate) fn split_chapters_value(&self) -> &str {
        if self.split_chapters.is_empty() {
            DEFAULT_SPLIT_CHAPTERS
        } else {
            &self.split_chapters
        }
    }

    #[must_use]
    pub(crate) fn blocked_tags_query(&self) -> String {
        let normalized = normalize(&self.blocked_tags);
        match TAG_TOKEN_RE.as_ref() {
            Some(regex) => regex
                .find_iter(&normalized)
                .map(|found| format!("-{}", found.as_str()))
                .collect::<Vec<_>>()
                .join(" "),
            None => String::new(),
        }
    }

    #[must_use]
    pub(crate) fn required_tags_query(&self) -> String {
        normalize(&self.required_tags)
    }

    #[must_use]
    pub(crate) fn score_thresh_query(&self) -> String {
        normalize(&self.score_thresh)
    }

    #[must_use]
    pub(crate) fn build(&self) -> Vec<Preference> {
        vec![
            switch(
                FULL_RESOLUTION,
                "Enable Full Image Resolutions",
                "Loads images at their full resolution. Full images often have absurd resolutions. Disabling this will speed up image loading at the tradeoff of image quality (usually not noticeable).",
                self.full_resolution,
                false,
            ),
            switch(
                BETTER_DETAILS,
                "Enable Better Manga Details",
                "Improves Manga Details by adding authors, tags, and chapter detection. Disabling this will load manga details and chapter lists faster, and reduce API calls.",
                self.better_details,
                false,
            ),
            list(
                SPLIT_CHAPTERS,
                "Split chapters by",
                &[
                    "Individual posts",
                    "Individual chapters (slower)",
                    "Merged chapters",
                ],
                &["posts", "chapters", "merged"],
                &self.split_chapters,
                DEFAULT_SPLIT_CHAPTERS,
            ),
            text(
                USERNAME,
                "Username",
                "Optional: e621 account username for authenticated requests",
                &self.username,
                "",
            ),
            text(
                API_KEY,
                "API key",
                "Optional: e621 account API key",
                &self.api_key,
                "",
            ),
            switch(
                ACCOUNT_BLOCKED_TAGS,
                "Hide posts with your account's blocked tags",
                "Shows a placeholder for pages with tags blocked in your e621 account",
                self.account_blocked_tags,
                false,
            ),
            switch(
                TAG_MODE_ENABLE,
                "Enable Tag Mode for Popular and Latest",
                "Order Popular by score and improve results for Latest (can result in duplicate pools). When disabled, Popular is ordered by number of posts rather than popularity.",
                self.tag_mode_enable,
                true,
            ),
            list(
                POPULAR_MODE,
                "Filter Popular by (Tag Mode)",
                &["Hot", "Week", "Month", "Year", "All Time"],
                &[
                    "order:hot",
                    "order:score date:week",
                    "order:score date:month",
                    "order:score date:year",
                    "order:score",
                ],
                &self.popular_mode,
                DEFAULT_POPULAR_MODE,
            ),
            text(
                BLOCKED_TAGS,
                "Blocked tags",
                "Space separated tags to leave out of searches. Not every match gets filtered (Tag Search Mode only)",
                &self.blocked_tags,
                DEFAULT_BLOCKED_TAGS,
            ),
            text(
                REQUIRED_TAGS,
                "Required tags",
                "Space separated tags every search result must match (Tag Search Mode only)",
                &self.required_tags,
                DEFAULT_REQUIRED_TAGS,
            ),
            text(
                SCORE_THRESH,
                "Score Threshold for Latest",
                "Filter out posts below this threshold in the Latest category (Tag Search Mode only)",
                &self.score_thresh,
                DEFAULT_SCORE_THRESH,
            ),
            list(
                CATEGORY,
                "Pool category filter for Popular and Latest (No Tag Mode)",
                &["Series only", "Collections only", "Both"],
                &["series", "collection", ""],
                &self.category,
                DEFAULT_CATEGORY,
            ),
        ]
    }
}

fn switch(key: &str, title: &str, summary: &str, current: bool, default: bool) -> Preference {
    Preference::SwitchPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(current),
        default,
    }
}

fn text(key: &str, title: &str, summary: &str, current: &str, default: &str) -> Preference {
    Preference::EditTextPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some(default.to_owned()),
        dialog_title: None,
        dialog_message: None,
        text: None,
    }
}

fn list(
    key: &str,
    title: &str,
    entries: &[&str],
    values: &[&str],
    current: &str,
    default: &str,
) -> Preference {
    Preference::ListPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some("%s".to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some(default.to_owned()),
        entries: entries.iter().map(|entry| (*entry).to_owned()).collect(),
        entry_values: values.iter().map(|value| (*value).to_owned()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_blocked_tags_into_negations() {
        let prefs = Prefs::default();
        assert_eq!(
            prefs.blocked_tags_query(),
            "-( gore necrophilia ) -( gore sex ) -mutilation -snuff -torture -gore_focus -character_prepared_as_food -castration -feces -urine -diaper -fart -burp_cloud"
        );
    }

    #[test]
    fn normalizes_required_tags_and_thresholds() {
        let prefs = Prefs {
            required_tags: "  score:>10 \n  mammal ".to_owned(),
            score_thresh: " 20 ".to_owned(),
            tag_mode_enable: false,
            ..Prefs::default()
        };
        assert_eq!(prefs.required_tags_query(), "score:>10 mammal");
        assert_eq!(prefs.score_thresh_query(), "20");
        assert_eq!(prefs.search_mode(), "pools");
    }
}
