use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default = "default_available_tags")]
    pub get_available_tags: bool,
}

const fn first_version() -> i32 {
    1
}

const fn default_available_tags() -> bool {
    true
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
        assert_eq!(
            source_id("18 Porn Comic", "en", 1),
            5_133_553_291_675_008_671
        );
        assert_eq!(source_id("HANMAN18", "zh", 1), 5_092_568_988_625_041_973);
        assert_eq!(
            source_id("HANMAN18", "zh", 2),
            source_id("hanman18", "zh", 2)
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
        assert_eq!(count, 3);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let porn_comic = site("eighteenporncomic").unwrap();
        assert_eq!(porn_comic.id, 5_133_553_291_675_008_671);
        assert_eq!(porn_comic.base_url, "https://18porncomic.com");
        assert!(porn_comic.get_available_tags);

        let club = site("manga18club").unwrap();
        assert_eq!(club.base_url, "https://manga18.club");
        assert!(club.get_available_tags);

        let hanman = site("hanman18").unwrap();
        assert_eq!(hanman.id, 5_092_568_988_625_041_973);
        assert_eq!(hanman.base_url, "https://hanman18.com");
        assert!(!hanman.get_available_tags);
    }
}
