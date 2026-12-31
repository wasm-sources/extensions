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
    pub url_suffix: String,
    #[serde(default)]
    pub genre_suffix: String,
    #[serde(default = "use_suffix_on_search")]
    pub use_suffix_on_search: bool,
    #[serde(default = "default_genres")]
    pub genres: Vec<(String, String)>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    PpLayout,
}

const fn first_version() -> i32 {
    1
}

const fn use_suffix_on_search() -> bool {
    true
}

fn default_genres() -> Vec<(String, String)> {
    vec![("Ver todos".to_owned(), String::new())]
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
        assert_eq!(source_id("VCP", "es", 1), 8_472_215_287_946_707_583);
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("VMP", "es", 2), source_id("vmp", "es", 2));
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
        let chochox = site("chochox").unwrap();
        assert_eq!(chochox.name, "ChoChoX");
        assert_eq!(chochox.base_url, "https://chochox.com");
        assert_eq!(chochox.url_suffix, "porno");
        assert_eq!(chochox.genre_suffix, "tag");
        assert!(!chochox.use_suffix_on_search);
        assert_eq!(chochox.genres.len(), 21);
        assert_eq!(chochox.quirks, Vec::<Quirk>::new());

        let vcp = site("vcpvmp").unwrap();
        assert_eq!(vcp.id, 8_472_215_287_946_707_583);
        assert_eq!(vcp.name, "VCP");
        assert_eq!(vcp.base_url, "https://vercomicsporno.com");
        assert_eq!(vcp.url_suffix, "sex-comixxx");
        assert_eq!(vcp.genre_suffix, "tags");
        assert!(vcp.use_suffix_on_search);
        assert_eq!(vcp.genres.len(), 20);
        assert_eq!(vcp.quirks, vec![Quirk::PpLayout]);
    }
}
