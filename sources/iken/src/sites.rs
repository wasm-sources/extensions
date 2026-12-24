use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ImageNoCache,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors independent upstream Iken boolean configuration flags"
)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default = "default_true")]
    pub send_update_views: bool,
    #[serde(default = "default_per_page")]
    pub per_page: i32,
    #[serde(default)]
    pub sort_pages_by_filename: bool,
    #[serde(default)]
    pub hide_novels_listed_as_comics: bool,
    #[serde(default)]
    pub chapter_pages_from_html: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn api_url(&self) -> String {
        self.api_url
            .clone()
            .unwrap_or_else(|| self.base_url.replace("https://", "https://api."))
    }

    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
}

const fn first_version() -> i32 {
    1
}

const fn default_true() -> bool {
    true
}

const fn default_per_page() -> i32 {
    18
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
        assert_eq!(source_id("Azora", "ar", 2), 2_482_399_499_047_903_203);
        assert_eq!(source_id("Orion Scans", "en", 1), 7_776_050_777_496_310_004);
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
        let azora = site("azora").unwrap();
        assert_eq!(azora.api_url(), "https://api.azorafly.com");
        assert_eq!(azora.per_page, 18);
        assert!(!azora.sort_pages_by_filename);
        assert!(!azora.hide_novels_listed_as_comics);
        assert!(azora.chapter_pages_from_html);

        let hive = site("hivescans").unwrap();
        assert!(hive.has_quirk(Quirk::ImageNoCache));

        let nyx = site("nyxscans").unwrap();
        assert!(nyx.hide_novels_listed_as_comics);
        assert!(nyx.chapter_pages_from_html);

        let sana = site("sanascans").unwrap();
        assert_eq!(sana.per_page, 30);
        assert!(sana.sort_pages_by_filename);

        let vortex = site("vortexscans").unwrap();
        assert!(vortex.hide_novels_listed_as_comics);
        assert!(vortex.chapter_pages_from_html);
    }
}
