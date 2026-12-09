use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

pub const DEFAULT_CATEGORIES: [&str; 33] = [
    "4-Koma",
    "Action",
    "Adventure",
    "Comedy",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "Josei",
    "Martial Arts",
    "Mecha",
    "Mystery",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-Fi",
    "Seinen",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Tragedy",
    "Yaoi",
    "Yuri",
];

pub const DEFAULT_STATUSES: [&str; 5] = ["Any", "Completed", "Ongoing", "Hiatus", "Cancelled"];

pub const DEFAULT_ORDERS: [&str; 4] = ["Title", "Views", "Latest upload", "Chapter count"];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default = "default_categories")]
    pub categories: Vec<String>,
    #[serde(default = "default_statuses")]
    pub statuses: Vec<String>,
    #[serde(default = "default_orders")]
    pub orders: Vec<String>,
}

const fn first_version() -> i32 {
    1
}

fn default_categories() -> Vec<String> {
    DEFAULT_CATEGORIES.iter().map(|s| (*s).to_owned()).collect()
}

fn default_statuses() -> Vec<String> {
    DEFAULT_STATUSES.iter().map(|s| (*s).to_owned()).collect()
}

fn default_orders() -> Vec<String> {
    DEFAULT_ORDERS.iter().map(|s| (*s).to_owned()).collect()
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

    const EXPLICIT_IDS: [(&str, i64); 2] = [
        ("Arc-Relight", 6_809_555_026_902_049_727),
        ("Assorted Scans", 8_088_090_686_762_347_480),
    ];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("HentaiFox", "ja", 1), 8_640_201_438_684_762_638);
        assert_eq!(source_id("Comix", "en", 2), source_id("comix", "en", 2));
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_expected_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                let expected = EXPLICIT_IDS
                    .iter()
                    .find(|(name, _)| *name == site.name)
                    .map_or_else(
                        || source_id(&site.name, &site.lang, site.version_id),
                        |(_, id)| *id,
                    );
                assert_eq!(site.id, expected, "{}", site.name);
                count += 1;
            }
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn descriptors_carry_site_config_and_defaults() {
        let arc = site("arcrelight").unwrap();
        assert_eq!(arc.id, 6_809_555_026_902_049_727);
        assert_eq!(arc.base_url, "https://arc-relight.com");
        assert_eq!(arc.categories.len(), 16);
        assert!(arc.categories.iter().any(|c| c == "Steins;Gate"));
        assert_eq!(arc.statuses.len(), 5);
        assert_eq!(arc.orders.len(), 4);

        let assorted = site("assortedscans").unwrap();
        assert_eq!(assorted.id, 8_088_090_686_762_347_480);
        assert_eq!(assorted.base_url, "https://assortedscans.com");
        assert_eq!(assorted.categories.len(), DEFAULT_CATEGORIES.len());
    }
}
