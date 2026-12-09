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
    #[serde(default = "default_product_path")]
    pub product_path: String,
    #[serde(default = "default_ebook_only")]
    pub ebook_only: bool,
}

const fn first_version() -> i32 {
    1
}

fn default_product_path() -> String {
    "catalogue/produit".to_owned()
}

const fn default_ebook_only() -> bool {
    true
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
        assert_eq!(source_id("Komiko", "fr", 1), 7_861_579_738_676_845_652);
        assert_eq!(source_id("Hot Manga", "fr", 1), 1_831_678_223_662_271_773);
        assert_eq!(source_id("Komiko", "fr", 2), source_id("komiko", "fr", 2));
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
        let komiko = site("komiko").unwrap();
        assert_eq!(komiko.base_url, "https://www.komiko.io");
        assert_eq!(komiko.api_url, None);
        assert_eq!(komiko.product_path, "catalogue/produit");
        assert!(komiko.ebook_only);

        let hotmanga = site("hotmanga").unwrap();
        assert_eq!(hotmanga.base_url, "https://www.hot-manga.fr");
        assert_eq!(
            hotmanga.api_url.as_deref(),
            Some("https://api.hot-manga.fr/v1")
        );
        assert_eq!(hotmanga.product_path, "produit");
        assert!(!hotmanga.ebook_only);
    }
}
