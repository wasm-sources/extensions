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
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    EzmangaGenres,
    QiscansGenres,
    LegacyPageListUrl,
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
        assert_eq!(source_id("EZmanga", "en", 5), 3_317_136_566_565_343_717);
        assert_eq!(source_id("QiScans", "en", 1), 5_806_040_666_300_479_660);
        assert_eq!(source_id("EZmanga", "en", 5), source_id("ezmanga", "en", 5));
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
        let ezmanga = site("ezmanga").unwrap();
        assert_eq!(ezmanga.id, 3_317_136_566_565_343_717);
        assert_eq!(ezmanga.base_url, "https://ezmanga.org");
        assert_eq!(ezmanga.api_url, "https://vapi.ezmanga.org/api/v1");
        assert_eq!(ezmanga.version_id, 5);
        assert!(ezmanga.quirks.contains(&Quirk::EzmangaGenres));
        assert!(ezmanga.quirks.contains(&Quirk::LegacyPageListUrl));

        let qiscans = site("qiscans").unwrap();
        assert_eq!(qiscans.id, 5_806_040_666_300_479_660);
        assert_eq!(qiscans.base_url, "https://qimanga.com");
        assert_eq!(qiscans.api_url, "https://api.qimanga.com/api/v1");
        assert_eq!(qiscans.version_id, 1);
        assert!(qiscans.quirks.contains(&Quirk::QiscansGenres));
    }
}
