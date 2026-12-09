use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ApiChapterUrls,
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
    pub manga_path: String,
    pub reader_path: String,
    #[serde(default)]
    pub id_prefix: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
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
        assert_eq!(source_id("Raw UwU", "ja", 1), 2_270_841_189_174_019_045);
        assert_eq!(source_id("RawSakura", "ja", 1), 3_101_702_738_832_986_286);
        assert_eq!(
            source_id("Rawdevart.art", "ja", 1),
            source_id("rawdevart.art", "ja", 1)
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
        assert_eq!(count, 3);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let rawuwu = site("rawuwu").unwrap();
        assert_eq!(rawuwu.id, 2_270_841_189_174_019_045);
        assert_eq!(rawuwu.base_url, "https://rawuwu.net");
        assert_eq!(rawuwu.manga_path, "raw");
        assert_eq!(rawuwu.reader_path, "read");
        assert_eq!(rawuwu.id_prefix, "");
        assert_eq!(rawuwu.quirks, Vec::new());

        let rawsakura = site("rawsakura").unwrap();
        assert_eq!(rawsakura.id, 3_101_702_738_832_986_286);
        assert_eq!(rawsakura.base_url, "https://rawsakura.org");
        assert_eq!(rawsakura.manga_path, "title");
        assert_eq!(rawsakura.reader_path, "reader");
        assert_eq!(rawsakura.id_prefix, "sa");
        assert_eq!(rawsakura.quirks, Vec::new());

        let rawdevartart = site("rawdevartart").unwrap();
        assert_eq!(rawdevartart.base_url, "https://rawdevart.art");
        assert_eq!(rawdevartart.manga_path, "g");
        assert_eq!(rawdevartart.reader_path, "read");
        assert_eq!(rawdevartart.id_prefix, "ne");
        assert!(rawdevartart.has_quirk(Quirk::ApiChapterUrls));
    }
}
