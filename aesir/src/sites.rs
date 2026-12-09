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
    pub api_url: String,
    pub cdn_url: String,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub extra_hosts: Vec<String>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ChapterIdInFragment,
    NextJsGenres,
}

const fn first_version() -> i32 {
    1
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
        assert_eq!(source_id("Kaguya", "id", 2), 3_822_381_168_124_807_791);
        assert_eq!(source_id("KumoPoi", "id", 1), 5_610_091_745_946_956_485);
        assert_eq!(source_id("Kaguya", "id", 2), source_id("kaguya", "id", 2));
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
        assert_eq!(count, 2);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let kaguya = site("kaguya").unwrap();
        assert_eq!(kaguya.version_id, 2);
        assert_eq!(kaguya.base_url, "https://01.kaguya.re");
        assert_eq!(kaguya.api_url, "https://tsuki.kaguya.re/api/v1");
        assert_eq!(kaguya.cdn_url, "https://storage.kaguyacdn.my.id");
        assert!(!kaguya.custom_base_url);
        assert_eq!(kaguya.extra_hosts, Vec::<String>::new());
        assert_eq!(kaguya.quirks, Vec::<Quirk>::new());

        let kumopoi = site("kumopoi").unwrap();
        assert_eq!(kumopoi.version_id, 1);
        assert_eq!(kumopoi.base_url, "https://beta.kumopoi.com");
        assert_eq!(kumopoi.api_url, "https://api.kumopoi.com/api/v1");
        assert_eq!(kumopoi.cdn_url, "https://kumo.gorae.my.id");
        assert!(kumopoi.custom_base_url);
        assert_eq!(kumopoi.extra_hosts, vec!["kumopoi.com"]);
        assert_eq!(
            kumopoi.quirks,
            vec![Quirk::ChapterIdInFragment, Quirk::NextJsGenres]
        );
    }
}
