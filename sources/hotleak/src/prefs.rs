use ext_common::api::{PrefValue, Preference};

pub(crate) const MEDIA_PAGE_SIZE: usize = 48;
pub(crate) const PAGES_PREF: &str = "posts_pages";
pub(crate) const PAGES_ALL: &str = "all";
const PAGES_MAX: usize = 50;
pub(crate) const INCLUDE_VIDEOS_PREF: &str = "include_videos";
pub(crate) const LOW_RES_PREF: &str = "low_res_images";

pub(crate) struct Settings {
    pub(crate) posts_pages: String,
    pub(crate) include_videos: bool,
    pub(crate) low_res: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            posts_pages: PAGES_ALL.to_owned(),
            include_videos: false,
            low_res: false,
        }
    }
}

impl Settings {
    pub(crate) fn max_pages(&self) -> usize {
        if self.posts_pages == PAGES_ALL {
            usize::MAX
        } else {
            self.posts_pages.parse().unwrap_or(usize::MAX)
        }
    }

    pub(crate) fn to_preferences(&self) -> Vec<Preference> {
        let mut entries = Vec::with_capacity(PAGES_MAX + 1);
        entries.push("All posts".to_owned());
        let mut entry_values = Vec::with_capacity(PAGES_MAX + 1);
        entry_values.push(PAGES_ALL.to_owned());
        for idx in 1..=PAGES_MAX {
            let unit = if idx == 1 { "page" } else { "pages" };
            let total = idx * MEDIA_PAGE_SIZE;
            entries.push(format!("{idx} {unit} ({total} posts)"));
            entry_values.push(idx.to_string());
        }
        vec![
            Preference::ListPreference {
                key: Some(PAGES_PREF.to_owned()),
                title: Some("Maximum posts to load".to_owned()),
                summary: Some(
                    "Fetching more posts costs more time and network traffic.\nCurrently: %s"
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.posts_pages.clone()),
                default: Some(PAGES_ALL.to_owned()),
                entries,
                entry_values,
            },
            Preference::SwitchPreference {
                key: Some(INCLUDE_VIDEOS_PREF.to_owned()),
                title: Some("Include video posts".to_owned()),
                summary: Some(
                    "List video posts as chapters. Their page shows the poster; open the chapter in WebView to watch the video."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.include_videos),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(LOW_RES_PREF.to_owned()),
                title: Some("Use low resolution images".to_owned()),
                summary: Some(
                    "Load thumbnails instead of full-size images to save data.".to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.low_res),
                default: false,
            },
        ]
    }

    pub(crate) fn apply(&mut self, position: usize, value: PrefValue) {
        match (position, value) {
            (0, PrefValue::Text(val)) => self.posts_pages = val,
            (1, PrefValue::Bool(val)) => self.include_videos = val,
            (2, PrefValue::Bool(val)) => self.low_res = val,
            _ => {}
        }
    }
}
