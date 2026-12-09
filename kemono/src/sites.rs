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
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default = "default_icons_on_img_host")]
    pub icons_on_img_host: bool,
}

const fn first_version() -> i32 {
    1
}

const fn default_icons_on_img_host() -> bool {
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
        assert_eq!(source_id("Coomer", "all", 1), 8_715_899_195_746_116_471);
        assert_eq!(source_id("Kemono", "all", 1), 2_011_050_813_940_802_605);
        assert_eq!(source_id("Pawchive", "all", 1), 4_284_527_942_812_494_681);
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
        let coomer = site("coomer").unwrap();
        assert_eq!(coomer.base_url, "https://coomer.st");
        assert!(coomer.icons_on_img_host);
        assert_eq!(coomer.types, vec!["OnlyFans", "Fansly", "CandFans"]);

        let kemono = site("kemono").unwrap();
        assert_eq!(kemono.base_url, "https://kemono.cr");
        assert!(kemono.icons_on_img_host);
        assert_eq!(kemono.types.len(), 8);

        let pawchive = site("pawchive").unwrap();
        assert_eq!(pawchive.base_url, "https://pawchive.pw");
        assert!(!pawchive.icons_on_img_host);
        assert_eq!(pawchive.types, vec!["Patreon", "Pixiv Fanbox"]);
    }
}
