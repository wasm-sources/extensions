use ext_common::api::{PrefValue, Preference};

use crate::filters::RATINGS;

const REFRESH: &str = "Requires Chapter List Refresh to Apply";

#[derive(Clone)]
pub(crate) struct Preferences {
    pub(crate) ratings: Vec<String>,
    pub(crate) chapters: ChapterPreferences,
    pub(crate) solve_captcha: bool,
}

#[derive(Clone)]
pub(crate) struct ChapterPreferences {
    pub(crate) volumes: bool,
    pub(crate) merge: bool,
    pub(crate) prefer_official: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            ratings: Vec::new(),
            chapters: ChapterPreferences {
                volumes: false,
                merge: false,
                prefer_official: true,
            },
            solve_captcha: false,
        }
    }
}

impl Preferences {
    pub(crate) fn set(&mut self, position: usize, value: PrefValue) {
        match (position, value) {
            (0, PrefValue::Multi(ratings)) => self.ratings = ratings,
            (1, PrefValue::Bool(value)) => self.chapters.volumes = value,
            (2, PrefValue::Bool(value)) => self.chapters.merge = value,
            (3, PrefValue::Bool(value)) => self.chapters.prefer_official = value,
            (4, PrefValue::Bool(value)) => self.solve_captcha = value,
            _ => {}
        }
    }

    pub(crate) fn list(&self) -> Vec<Preference> {
        let summary = self
            .ratings
            .iter()
            .map(|value| {
                RATINGS
                    .iter()
                    .find(|(_, key)| key == value)
                    .map_or(value.as_str(), |(label, _)| *label)
            })
            .collect::<Vec<_>>()
            .join(", ");
        vec![
            Preference::MultiSelectListPreference {
                key: Some("pref_content_rating".to_owned()),
                title: Some("Content Rating (All by default)".to_owned()),
                summary: Some(summary),
                visible: true,
                enabled: true,
                current_value: Some(self.ratings.clone()),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: RATINGS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: RATINGS
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            },
            switch(
                "show_as_volumes",
                "Prefer Volume Release",
                Some(&format!(
                    "Lists only the chapters collected in volumes. {REFRESH}"
                )),
                self.chapters.volumes,
                false,
                true,
            ),
            switch(
                "merge_chapters",
                "Merge duplicate chapters",
                Some(REFRESH),
                self.chapters.merge,
                false,
                true,
            ),
            switch(
                "prefer_official",
                "Prefer official chapters",
                None,
                self.chapters.prefer_official,
                true,
                self.chapters.merge,
            ),
            switch(
                "solve_captcha",
                "Automatically solve shape-selecting captcha",
                None,
                self.solve_captcha,
                false,
                true,
            ),
        ]
    }
}

fn switch(
    key: &str,
    title: &str,
    summary: Option<&str>,
    value: bool,
    default: bool,
    enabled: bool,
) -> Preference {
    Preference::SwitchPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: summary.map(str::to_owned),
        visible: true,
        enabled,
        current_value: Some(value),
        default,
    }
}
