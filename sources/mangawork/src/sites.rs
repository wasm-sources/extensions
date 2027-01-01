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
    pub explicit_id: bool,
    #[serde(default = "series_path")]
    pub series_path: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
    #[serde(default)]
    pub order_options: Vec<Choice>,
    #[serde(default)]
    pub status_options: Vec<Choice>,
    #[serde(default)]
    pub type_options: Vec<Choice>,
    #[serde(default)]
    pub genre_options: Vec<Choice>,
    #[serde(default)]
    pub year_options: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Choice {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    PortugueseChapterDates,
}

fn series_path() -> String {
    "series".to_owned()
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
        assert_eq!(source_id("Comix", "en", 2), source_id("comix", "en", 2));
        assert_eq!(
            source_id("Capitoons", "pt-BR", 1),
            source_id("capitoons", "pt-BR", 1)
        );
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                if site.explicit_id {
                    let known = [4_475_020_039_832_513_819_i64, 3_359_822_911_747_375_789];
                    assert!(known.contains(&site.id), "{}", site.name);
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
        assert_eq!(count, 2);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let apecomics = site("apecomics").unwrap();
        assert_eq!(apecomics.base_url, "https://capitoons.com");
        assert_eq!(apecomics.order_options.len(), 5);
        assert_eq!(apecomics.year_options.first().unwrap().value, "2026");
    }
}
