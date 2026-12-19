use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ComicBorderPopular,
    ShonenJumpPlusSeriesPages,
    YoruSundayCollection,
    NullStatusUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilterOption {
    pub label: String,
    #[serde(default)]
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Magazine {
    pub database_id: String,
    pub title: String,
}

impl Magazine {
    #[must_use]
    pub fn url(&self) -> String {
        format!("/magazine/{}", self.database_id)
    }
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
    #[serde(default = "default_true")]
    pub supports_latest: bool,
    #[serde(default)]
    pub series_list_ids: Vec<String>,
    #[serde(default)]
    pub filter_options: Vec<FilterOption>,
    #[serde(default)]
    pub magazines: Vec<Magazine>,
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

const fn default_true() -> bool {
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
        assert_eq!(source_id("Comic Gardo", "ja", 1), 3_118_962_894_631_295_374);
        assert_eq!(
            source_id("Comic Y-OURs", "ja", 1),
            6_785_510_785_647_577_495
        );
        assert_eq!(
            source_id("Comic Gardo", "ja", 2),
            source_id("comic gardo", "ja", 2)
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
        assert_eq!(count, 19);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let gardo = site("comicgardo").unwrap();
        assert_eq!(gardo.id, 3_118_962_894_631_295_374);
        assert_eq!(gardo.base_url, "https://comic-gardo.com");
        assert!(gardo.supports_latest);
        assert_eq!(gardo.series_list_ids, vec!["10834108156664921090"]);
        assert_eq!(gardo.filter_options.len(), 3);

        let border = site("comicborder").unwrap();
        assert!(!border.supports_latest);
        assert!(border.has_quirk(Quirk::ComicBorderPopular));

        let zenon = site("zenon").unwrap();
        assert!(zenon.has_quirk(Quirk::NullStatusUnavailable));
    }
}
