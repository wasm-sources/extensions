use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    TitleCleaning,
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
    #[serde(default = "default_manga_path")]
    pub manga_path: String,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

const fn first_version() -> i32 {
    1
}

fn default_manga_path() -> String {
    "manga".to_owned()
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
        assert_eq!(source_id("Hipertoon", "pt-BR", 1), 977_626_289_899_996_655);
        assert_eq!(source_id("Hiperdex", "en", 1), 3_064_755_045_370_217_842);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_expected_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                if site.name == "Hipercool" {
                    assert_eq!(site.id, 2_379_514_871_370_953_957);
                } else {
                    assert_eq!(
                        site.id,
                        source_id(&site.name, &site.lang, site.version_id),
                        "{}",
                        site.name
                    );
                }
                count += 1;
            }
        }
        assert_eq!(count, 3);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let hiperdex = site("hiperdex").unwrap();
        assert_eq!(hiperdex.base_url, "https://hiperdex.tv");
        assert!(hiperdex.custom_base_url);
        assert_eq!(
            hiperdex.headers,
            vec![("x-cfg-auth".to_owned(), "yceqt7qgu004".to_owned())]
        );
        assert_eq!(hiperdex.quirks, vec![Quirk::TitleCleaning]);

        let hipercool = site("hipercool").unwrap();
        assert_eq!(hipercool.base_url, "https://lerhentais.com");
        assert!(hipercool.custom_base_url);
        assert_eq!(
            hipercool.headers,
            vec![("x-flux-node".to_owned(), "G2ZsDdWhUwdU82Vw".to_owned())]
        );
        assert_eq!(hipercool.quirks, Vec::<Quirk>::new());

        let hipertoon = site("hipertoon").unwrap();
        assert_eq!(hipertoon.base_url, "https://hipertoon.com");
        assert!(!hipertoon.custom_base_url);
        assert_eq!(hipertoon.headers, Vec::<(String, String)>::new());
        assert_eq!(hipertoon.quirks, Vec::<Quirk>::new());
    }
}
