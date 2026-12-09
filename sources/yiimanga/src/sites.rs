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
    pub manga_path: String,
    #[serde(default = "search_param")]
    pub search_param: String,
    #[serde(default)]
    pub popular_path: Option<String>,
    #[serde(default)]
    pub supports_filter_fetching: bool,
    #[serde(default)]
    pub supports_latest: Option<bool>,
    #[serde(default = "genre_path")]
    pub genre_path: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    SpanishGenreFilters,
    GenrePageWithoutSegment,
    HomepagePopular,
}

fn genre_path() -> String {
    "genre".to_owned()
}

const fn first_version() -> i32 {
    1
}

fn search_param() -> String {
    "s".to_owned()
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
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("HentaiFox", "ja", 1), 8_640_201_438_684_762_638);
        assert_eq!(source_id("Comix", "en", 2), source_id("comix", "en", 2));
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
        assert_eq!(count, 12);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let manhwaddict = site("manhwaddict").unwrap();
        assert_eq!(manhwaddict.id, 562_792_527_363_909_585);
        assert_eq!(manhwaddict.base_url, "https://manhwaddict.com");
        assert_eq!(manhwaddict.search_param, "q");
        assert_eq!(manhwaddict.popular_path, None);
        assert!(!manhwaddict.supports_filter_fetching);
        let hentai20 = site("hentai20lol").unwrap();
        assert_eq!(hentai20.popular_path.as_deref(), Some("manga-lists"));
        assert!(hentai20.supports_filter_fetching);
        assert_eq!(site("manhwaonline").unwrap().search_param, "s");
    }
}
