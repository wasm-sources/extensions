use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilterOption {
    pub label: String,
    pub path: String,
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
    pub extra_filter_options: Vec<FilterOption>,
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

    const EXPLICIT_IDS: &[(&str, i64)] = &[("G-Comi", 7_310_112_963_091_407_823)];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Mangalt", "ja", 1), 1_153_097_454_471_755_439);
        assert_eq!(source_id("MagKan", "ja", 1), 8_826_192_789_792_786_070);
        assert_eq!(
            source_id("Champion Cross", "ja", 2),
            source_id("champion cross", "ja", 2)
        );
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
        assert_eq!(count, 29);
    }

    #[test]
    fn descriptors_carry_gradle_and_site_overrides() {
        let champion = site("championcross").unwrap();
        assert_eq!(champion.version_id, 2);
        assert_eq!(champion.base_url, "https://championcross.jp");

        let gcomi = site("gcomi").unwrap();
        assert_eq!(gcomi.id, 7_310_112_963_091_407_823);

        let younganimal = site("younganimal").unwrap();
        assert_eq!(
            younganimal.extra_filter_options,
            vec![FilterOption {
                label: "グラビア".to_owned(),
                path: "/category/gravure".to_owned(),
            }]
        );

        let mangalt = site("mangalt").unwrap();
        assert_eq!(mangalt.extra_filter_options, Vec::new());
        assert_eq!(mangalt.version_id, 1);
    }
}
