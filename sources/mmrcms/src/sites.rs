use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    OnmaDetails,
    UtsukushiiPopularUrl,
    ReadComicsOnlineLayout,
    GoogleDrivePageRewrite,
    ScanVfDirectoryUrls,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default = "default_item_path")]
    pub item_path: String,
    #[serde(default = "default_true")]
    pub fetch_filter_options: bool,
    #[serde(default = "default_true")]
    pub supports_advanced_search: bool,
    #[serde(default = "default_details_title_selector")]
    pub details_title_selector: String,
    #[serde(default = "default_search_manga_selector")]
    pub search_manga_selector: String,
    #[serde(default)]
    pub chapter_name_prefix: String,
    #[serde(default)]
    pub chapter_string: Option<String>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    #[must_use]
    pub fn resolved_chapter_string(&self) -> &str {
        if let Some(s) = &self.chapter_string {
            return s;
        }
        match self.lang.as_str() {
            "es" => "Capítulo",
            "fr" => "Chapitre",
            _ => "Chapter",
        }
    }
}

const fn first_version() -> i32 {
    1
}

const fn default_true() -> bool {
    true
}

fn default_item_path() -> String {
    "manga".to_owned()
}

fn default_details_title_selector() -> String {
    ".listmanga-header, .widget-title".to_owned()
}

fn default_search_manga_selector() -> String {
    "div.media".to_owned()
}

pub fn descriptor(path: &Path) -> Result<Descriptor<Site>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn site(stem: &str) -> Result<Site, String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("sites")
        .join(format!("{stem}.json"));
    descriptor(&path)?
        .sites
        .into_iter()
        .next()
        .ok_or_else(|| format!("{stem} has no site"))
}

#[must_use]
pub fn source_id(name: &str, lang: &str, version_id: i32) -> i64 {
    let key = format!("{}/{lang}/{version_id}", name.to_lowercase());
    let digest = Md5::digest(key.as_bytes());
    let bytes = [
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ];
    i64::from_be_bytes(bytes) & i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Utsukushii", "bg", 1), 4_406_556_873_729_219_957);
        assert_eq!(source_id("Scan VF", "fr", 1), 2_455_131_357_585_282_669);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                assert_eq!(
                    site.id,
                    source_id(&site.name, &site.lang, site.version_id),
                    "{}",
                    site.name
                );
                count += 1;
            }
        }
        assert_eq!(count, 5);
    }
}
