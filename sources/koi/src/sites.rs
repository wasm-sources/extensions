use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    ExcludeNovels,
    PanomicPasscode,
    MeDamTruyenLayout,
    WpRestPages,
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
    #[serde(default = "default_manga_path")]
    pub manga_path: String,
    #[serde(default = "default_popular_path")]
    pub popular_path: String,
    #[serde(default = "default_filter_tabs")]
    pub filter_tabs: Vec<(String, String)>,
    #[serde(default = "default_chapter_manga_link_selector")]
    pub chapter_manga_link_selector: String,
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

fn default_manga_path() -> String {
    "truyen-tranh".to_owned()
}

fn default_popular_path() -> String {
    "nhieu-xem-nhat".to_owned()
}

fn default_filter_tabs() -> Vec<(String, String)> {
    vec![
        ("Thể loại".to_owned(), "#nav-tags".to_owned()),
        ("Nhóm".to_owned(), "#nav-teams".to_owned()),
        ("Loạt Truyện".to_owned(), "#nav-series".to_owned()),
        ("Từ khóa".to_owned(), "#nav-hashtags".to_owned()),
    ]
}

fn default_chapter_manga_link_selector() -> String {
    "#post-category-link".to_owned()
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
        assert_eq!(
            source_id("TuSachXinhXinh", "vi", 1),
            8_868_105_176_150_575_136
        );
        assert_eq!(source_id("SoaiCaComic", "vi", 1), 1_014_180_023_829_533_732);
        assert_eq!(
            source_id("Team Lạnh Lùng", "vi", 1),
            1_832_370_231_745_386_795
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
        assert_eq!(count, 5);
    }

    #[test]
    fn descriptors_carry_site_overrides() {
        let tusach = site("tusachxinhxinh").unwrap();
        assert!(!tusach.custom_base_url);
        assert_eq!(tusach.manga_path, "truyen-tranh");
        assert_eq!(tusach.popular_path, "nhieu-xem-nhat");

        let soaica = site("soaicacomic").unwrap();
        assert!(soaica.custom_base_url);
        assert_eq!(soaica.popular_path, "xem-nhieu-nhat");

        let panomic = site("panomic").unwrap();
        assert_eq!(panomic.manga_path, "truyen");
        assert!(panomic.has_quirk(Quirk::PanomicPasscode));
        assert!(panomic.has_quirk(Quirk::ExcludeNovels));

        let medam = site("medamtruyen").unwrap();
        assert_eq!(medam.manga_path, "truyen");
        assert_eq!(medam.filter_tabs.len(), 3);
        assert!(medam.has_quirk(Quirk::MeDamTruyenLayout));
    }
}
