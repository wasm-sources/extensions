use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ShiroDoujin,
    ThaiMonths,
    DataSrcPages,
    CanvasPages,
    MangapoiDeeplink,
    RankerManga,
    HaremManga,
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
    #[serde(default = "default_date_format")]
    pub date_format: String,
    #[serde(default = "default_date_locale")]
    pub date_locale: String,
    #[serde(default = "default_search_path")]
    pub search_path: String,
    #[serde(default = "default_type_filter_values")]
    pub type_filter_values: Vec<(String, String)>,
    #[serde(default)]
    pub has_project_page: bool,
    #[serde(default = "default_project_page_string")]
    pub project_page_string: String,
    #[serde(default = "default_true")]
    pub supports_filter_fetching: bool,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
}

const fn first_version() -> i32 {
    1
}

const fn default_true() -> bool {
    true
}

fn default_date_format() -> String {
    "MMM d, yyyy".to_owned()
}

fn default_date_locale() -> String {
    "en".to_owned()
}

fn default_search_path() -> String {
    "advanced-search".to_owned()
}

fn default_project_page_string() -> String {
    "/project-list".to_owned()
}

fn default_type_filter_values() -> Vec<(String, String)> {
    vec![
        ("All".to_owned(), String::new()),
        ("Manga".to_owned(), "Manga".to_owned()),
        ("Manhua".to_owned(), "Manhua".to_owned()),
        ("Manhwa".to_owned(), "Manhwa".to_owned()),
        ("One-Shot".to_owned(), "One-Shot".to_owned()),
        ("Doujin".to_owned(), "Doujin".to_owned()),
    ]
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
    let mut bytes = [0; 8];
    for (dest, byte) in bytes.iter_mut().zip(digest) {
        *dest = byte;
    }
    i64::from_be_bytes(bytes) & i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("CrotPedia", "id", 1), 4_023_890_583_976_163_058);
        assert_eq!(
            source_id("Maid - Manga", "id", 1),
            5_716_614_438_725_518_956
        );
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
        assert_eq!(count, 7);
    }

    #[test]
    fn descriptors_carry_the_site_overrides() {
        let maid = site("maidmanga").unwrap();
        assert_eq!(maid.date_format, "MMMM d, yyyy");
        assert_eq!(maid.date_locale, "id");
        assert!(maid.has_project_page);
        assert!(maid.supports_filter_fetching);

        let oremanga = site("oremanga").unwrap();
        assert_eq!(oremanga.search_path, "advance-search");
        assert!(oremanga.has_quirk(Quirk::ThaiMonths));
        assert!(oremanga.has_quirk(Quirk::CanvasPages));

        let mangapoi = site("mangapoi").unwrap();
        assert!(mangapoi.custom_base_url);
        assert!(mangapoi.has_quirk(Quirk::DataSrcPages));
        assert!(mangapoi.has_quirk(Quirk::MangapoiDeeplink));

        let ranker = site("rankermanga").unwrap();
        assert!(!ranker.supports_filter_fetching);
        assert!(ranker.has_quirk(Quirk::RankerManga));
    }
}
