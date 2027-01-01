use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    JmangaFilters,
    MangaNowFilters,
    RawOtakuFilters,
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
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default = "default_page_param")]
    pub page_param: String,
    #[serde(default = "default_search_path")]
    pub search_path_segment: String,
    #[serde(default = "default_search_keyword")]
    pub search_keyword: String,
    #[serde(default = "default_chapter_id_select")]
    pub chapter_id_select: String,
    #[serde(default = "default_ajax_url_template")]
    pub ajax_url_template: String,
    #[serde(default = "default_page_list_selector")]
    pub page_list_selector: String,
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

fn default_page_param() -> String {
    "page".to_owned()
}

fn default_search_path() -> String {
    "search".to_owned()
}

fn default_search_keyword() -> String {
    "keyword".to_owned()
}

fn default_chapter_id_select() -> String {
    "en-chapters".to_owned()
}

fn default_ajax_url_template() -> String {
    "{baseUrl}/ajax/image/list/{id}?mode=vertical".to_owned()
}

fn default_page_list_selector() -> String {
    ".container-reader-chapter > div > img".to_owned()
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
        assert_eq!(source_id("Jmanga", "ja", 1), 6_141_590_427_749_684_419);
        assert_eq!(source_id("Raw Otaku", "ja", 1), 7_370_546_749_583_817_262);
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
}
