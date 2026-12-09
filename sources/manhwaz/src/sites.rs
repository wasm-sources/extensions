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
    pub custom_base_url: bool,
    #[serde(default = "default_author_heading")]
    pub manga_details_author_heading: String,
    #[serde(default = "default_status_heading")]
    pub manga_details_status_heading: String,
    #[serde(default = "default_search_path")]
    pub search_path: String,
    #[serde(default = "default_popular_selector")]
    pub popular_manga_selector: String,
    #[serde(default = "default_latest_selector")]
    pub latest_updates_selector: String,
    #[serde(default = "default_next_page_selector")]
    pub latest_updates_next_page_selector: Option<String>,
    #[serde(default = "default_chapter_list_selector")]
    pub chapter_list_selector: String,
    #[serde(default = "default_page_list_selector")]
    pub page_list_selector: String,
    #[serde(default = "default_genre_list_selector")]
    pub genre_list_selector: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    GenreMetaName,
    AjaxReadMoreChapters,
}

const fn first_version() -> i32 {
    1
}

fn default_author_heading() -> String {
    "author(s)".to_owned()
}

fn default_status_heading() -> String {
    "status".to_owned()
}

fn default_search_path() -> String {
    "search".to_owned()
}

fn default_popular_selector() -> String {
    "#slide-top > .item".to_owned()
}

fn default_latest_selector() -> String {
    ".page-item-detail".to_owned()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde default fn for Option<String>"
)]
fn default_next_page_selector() -> Option<String> {
    Some("ul.pager a[rel=next]".to_owned())
}

fn default_chapter_list_selector() -> String {
    "li.wp-manga-chapter".to_owned()
}

fn default_page_list_selector() -> String {
    "div.page-break img".to_owned()
}

fn default_genre_list_selector() -> String {
    "ul.page-genres li a".to_owned()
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
        assert_eq!(source_id("SayHentai", "vi", 1), 4_370_817_879_994_829_481);
        assert_eq!(source_id("MeHentai", "vi", 1), 1_503_074_002_208_879_050);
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
    fn descriptors_carry_site_overrides() {
        let mehentai = site("mehentai").unwrap();
        assert_eq!(mehentai.search_path, "tim-kiem");
        assert_eq!(mehentai.popular_manga_selector, ".main-content .item");
        assert!(!mehentai.custom_base_url);
        assert_eq!(mehentai.quirks, Vec::new());

        let sayhentai = site("sayhentai").unwrap();
        assert_eq!(sayhentai.search_path, "search");
        assert!(sayhentai.custom_base_url);
        assert_eq!(sayhentai.genre_list_selector, "ul.genres-grid li a");
        assert!(sayhentai.has_quirk(Quirk::GenreMetaName));
        assert!(sayhentai.has_quirk(Quirk::AjaxReadMoreChapters));
    }
}
