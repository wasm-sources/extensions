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
    pub api_url: Option<String>,
    #[serde(default)]
    pub cdn_url: Option<String>,
    #[serde(default)]
    pub enable_login: bool,
    #[serde(default)]
    pub fetch_badge: bool,
    #[serde(default)]
    pub cover_path: String,
    #[serde(default = "default_manga_sub_directory")]
    pub manga_sub_directory: String,
    #[serde(default = "default_latest_sort_by")]
    pub latest_sort_by: String,
    #[serde(default = "default_rating_max")]
    pub rating_max: i32,
}

impl Site {
    #[must_use]
    pub fn resolved_api_url(&self) -> String {
        self.api_url
            .clone()
            .unwrap_or_else(|| self.base_url.replace("://", "://api."))
    }

    #[must_use]
    pub fn resolved_cdn_url(&self) -> String {
        self.cdn_url
            .clone()
            .unwrap_or_else(|| self.resolved_api_url())
    }
}

const fn first_version() -> i32 {
    1
}

fn default_manga_sub_directory() -> String {
    "series".to_owned()
}

fn default_latest_sort_by() -> String {
    "desc".to_owned()
}

const fn default_rating_max() -> i32 {
    5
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
        assert_eq!(source_id("Lua Scans", "en", 3), 972_271_455_406_675_873);
        assert_eq!(source_id("Omega Scans", "en", 2), 1_534_451_209_269_193_504);
        assert_eq!(
            source_id("Lua Scans", "en", 3),
            source_id("lua scans", "en", 3)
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
        let lua = site("luascans").unwrap();
        assert_eq!(lua.base_url, "https://luacomic.org");
        assert_eq!(lua.resolved_api_url(), "https://api.luacomic.org");
        assert_eq!(lua.latest_sort_by, "asc");
        assert!(!lua.enable_login);
        assert!(!lua.fetch_badge);

        let omega = site("omegascans").unwrap();
        assert_eq!(omega.base_url, "https://omegascans.org");
        assert_eq!(omega.resolved_api_url(), "https://api.omegascans.org");
        assert_eq!(omega.latest_sort_by, "desc");
        assert!(omega.enable_login);
        assert!(omega.fetch_badge);
    }
}
