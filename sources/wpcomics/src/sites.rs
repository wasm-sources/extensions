use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent Kotlin configuration fields"
)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub auto_change_domain: bool,
    #[serde(default = "popular_path")]
    pub popular_path: String,
    #[serde(default = "search_path")]
    pub search_path: String,
    #[serde(default = "query_param")]
    pub query_param: String,
    #[serde(default)]
    pub manga_url_directory: Option<String>,
    #[serde(default)]
    pub use_chapter_list_api: bool,
    #[serde(default)]
    pub net_truyen_sort: bool,
    #[serde(default)]
    pub genres_selector: Option<String>,
    #[serde(default)]
    pub genres_url_delimiter: Option<String>,
    #[serde(default)]
    pub page_list_selector: Option<String>,
    #[serde(default)]
    pub date_zone_offset_secs: Option<i32>,
    #[serde(default = "default_gmt_offset")]
    pub gmt_offset: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    #[must_use]
    pub fn is_configurable(&self) -> bool {
        self.custom_base_url || self.auto_change_domain
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    DocTruyen3QStyle,
    DocTruyen3QPageList,
    TopTruyenPageList,
    TopTruyenStaticGenres,
    NetTruyenCoApi,
    QueryParamGenre,
    BlKomikStatusAndSort,
    Raw18DetailsAndStatus,
    NetTruyenViet,
}

const fn first_version() -> i32 {
    1
}

fn popular_path() -> String {
    "hot".to_owned()
}

fn search_path() -> String {
    "tim-truyen".to_owned()
}

fn query_param() -> String {
    "keyword".to_owned()
}

fn default_gmt_offset() -> String {
    "+0500".to_owned()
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
        assert_eq!(count, 11);
    }

    #[test]
    fn recorded_site_descriptors_match_expected_ids() {
        assert_eq!(site("doctruyen3q").unwrap().id, 6_168_143_505_244_976_507);
        assert_eq!(site("nhattruyen").unwrap().id, 6_861_496_002_170_366_525);
        assert_eq!(site("toptruyen").unwrap().id, 1_166_901_607_721_102_706);
    }
}
