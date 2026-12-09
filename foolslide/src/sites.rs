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
    pub url_modifier: String,
    #[serde(default = "enabled")]
    pub supports_latest: bool,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default = "groups")]
    pub popular_selector: String,
    #[serde(default = "next_page")]
    pub popular_next_page_selector: String,
    #[serde(default = "groups")]
    pub latest_selector: String,
    #[serde(default = "latest_next_page")]
    pub latest_next_page_selector: Option<String>,
    #[serde(default = "groups")]
    pub search_selector: String,
    #[serde(default = "search_next_page")]
    pub search_next_page_selector: String,
    #[serde(default = "details_info")]
    pub manga_details_info_selector: String,
    #[serde(default = "chapter_list")]
    pub chapter_list_selector: String,
    #[serde(default = "chapter_date")]
    pub chapter_date_selector: String,
    #[serde(default = "chapter_url")]
    pub chapter_url_selector: String,
    #[serde(default = "enabled")]
    pub allow_adult: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    SeinagiLinks,
    NoraLinks,
    SpanishDescription,
    FullSizeDetailsCover,
    LatestFromDirectory,
    UniqueLatestAsPopular,
    ChapterNumberFromUrl,
    SelectiveUpdate,
}

const fn first_version() -> i32 {
    1
}

const fn enabled() -> bool {
    true
}

fn groups() -> String {
    "div.group".to_owned()
}

fn next_page() -> String {
    "div.next".to_owned()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde default for a nullable selector"
)]
fn latest_next_page() -> Option<String> {
    Some(next_page())
}

fn search_next_page() -> String {
    "a:has(span.next)".to_owned()
}

fn details_info() -> String {
    "div.info".to_owned()
}

fn chapter_list() -> String {
    "div.group div.element, div.list div.element".to_owned()
}

fn chapter_date() -> String {
    "div.meta_r".to_owned()
}

fn chapter_url() -> String {
    "a[title]".to_owned()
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
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut packages = 0;
        let mut sources = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            packages += 1;
            for site in descriptor.sites {
                assert_eq!(
                    site.id,
                    source_id(&site.name, &site.lang, site.version_id),
                    "{}",
                    site.name
                );
                sources += 1;
            }
        }
        assert_eq!(packages, 10);
        assert_eq!(sources, 12);
    }

    #[test]
    fn descriptor_overrides_match_the_originals() {
        assert_eq!(site("nifteam").unwrap().url_modifier, "/slide");
        assert!(site("foolslidecustomizable").unwrap().custom_base_url);
        assert!(!site("juinjutsuteamreader").unwrap().supports_latest);
        assert_eq!(
            site("deathtollscans").unwrap().id,
            4_722_346_859_737_894_698
        );
    }
}
