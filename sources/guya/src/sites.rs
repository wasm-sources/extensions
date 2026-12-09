use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    FilterByLangSuffix,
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
    pub quirks: Vec<Quirk>,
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
        assert_eq!(source_id("Guya", "en", 1), 4_637_971_935_551_651_734);
        assert_eq!(source_id("Hachirumi", "en", 1), 593_241_987_912_872_030);
        assert_eq!(
            source_id("Danke fürs Lesen", "en", 1),
            370_316_150_648_855_996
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
        assert_eq!(count, 6);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let guya = site("guya").unwrap();
        assert_eq!(guya.id, 4_637_971_935_551_651_734);
        assert_eq!(guya.base_url, "https://guya.cubari.moe");
        assert_eq!(guya.quirks, Vec::<Quirk>::new());

        let mt = descriptor(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("sites")
                .join("magicaltranslators.json"),
        )
        .unwrap();
        assert_eq!(mt.sites.len(), 3);
        assert!(
            mt.sites
                .iter()
                .all(|site| site.quirks == vec![Quirk::FilterByLangSuffix])
        );
    }
}
