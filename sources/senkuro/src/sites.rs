use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mirror {
    #[serde(default)]
    pub name: String,
    pub url: String,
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
    #[serde(default)]
    pub mirrors: Vec<Mirror>,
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
        assert_eq!(source_id("Senkuro", "ru", 1), 1_452_500_215_874_655_811);
        assert_eq!(source_id("Senkognito", "ru", 1), 8_393_977_756_208_732_343);
        assert_eq!(source_id("Senkuro", "ru", 2), source_id("senkuro", "ru", 2));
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
        let senkuro = site("senkuro").unwrap();
        assert_eq!(senkuro.id, 1_452_500_215_874_655_811);
        assert_eq!(senkuro.base_url, "https://senkuro.me");
        assert_eq!(senkuro.mirrors.len(), 2);
        assert_eq!(senkuro.mirrors.first().unwrap().name, "Россия");
        assert_eq!(senkuro.mirrors.get(1).unwrap().url, "https://senkuro.com");

        let senkognito = site("senkognito").unwrap();
        assert_eq!(senkognito.id, 8_393_977_756_208_732_343);
        assert_eq!(senkognito.base_url, "https://senkuro.me");
        assert_eq!(senkognito.mirrors.len(), 2);
        assert_eq!(
            senkognito.mirrors.get(1).unwrap().url,
            "https://senkognito.com"
        );
    }
}
