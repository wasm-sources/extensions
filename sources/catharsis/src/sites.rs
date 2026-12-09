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
    pub custom_base_url: bool,
    pub api_path: String,
    pub manga_path: String,
    pub system_header: String,
    pub system_id: String,
    #[serde(default)]
    pub default_type: Option<String>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    MangaKeyId,
    ApiAcceptHeader,
    ImageQualityPreference,
    CatharsisWorldReader,
    NextJsSeriesDetails,
    DateCreatedOnly,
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
        assert_eq!(
            source_id("Catharsis World", "es", 3),
            2_240_276_887_816_651_754
        );
        assert_eq!(source_id("Aedex", "es", 1), 4_334_604_114_708_629_478);
        assert_eq!(
            source_id("Catharsis World", "es", 3),
            source_id("catharsis world", "es", 3)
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
        assert_eq!(count, 2);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let cw = site("catharsisworld").unwrap();
        assert_eq!(cw.id, 2_240_276_887_816_651_754);
        assert_eq!(cw.version_id, 3);
        assert!(cw.custom_base_url);
        assert_eq!(cw.api_path, "/api");
        assert_eq!(cw.manga_path, "manga");
        assert_eq!(cw.default_type.as_deref(), Some("Manga"));
        assert!(cw.quirks.contains(&Quirk::CatharsisWorldReader));

        let aedex = site("aedex").unwrap();
        assert_eq!(aedex.id, 4_334_604_114_708_629_478);
        assert_eq!(aedex.version_id, 1);
        assert!(!aedex.custom_base_url);
        assert_eq!(aedex.api_path, "/api/backend");
        assert_eq!(aedex.manga_path, "comic");
        assert_eq!(aedex.default_type, None);
        assert!(aedex.quirks.contains(&Quirk::NextJsSeriesDetails));
        assert!(aedex.quirks.contains(&Quirk::DateCreatedOnly));
    }
}
