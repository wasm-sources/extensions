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
    pub is_hentai_site: bool,
    #[serde(default)]
    pub api_base_url: Option<String>,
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

    const EXPLICIT_ID_SITES: &[&str] = &["Hentai.cat"];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Fansubs.cat", "ca", 1), 3_974_404_971_892_520_732);
        assert_eq!(
            source_id("Fansubs.cat", "ca", 1),
            source_id("fansubs.cat", "ca", 1)
        );
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_expected_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            for site in descriptor.sites {
                if !EXPLICIT_ID_SITES.contains(&site.name.as_str()) {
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
        let fansubs = site("fansubscat").unwrap();
        assert_eq!(fansubs.id, 3_974_404_971_892_520_732);
        assert_eq!(fansubs.base_url, "https://manga.fansubs.cat");
        assert!(!fansubs.is_hentai_site);
        assert_eq!(fansubs.api_base_url, None);

        let hentai = site("fansubscathentai").unwrap();
        assert_eq!(hentai.id, 7_575_385_310_756_416_449);
        assert_eq!(hentai.base_url, "https://manga.hentai.cat");
        assert!(hentai.is_hentai_site);
        assert_eq!(hentai.api_base_url, None);
    }
}
