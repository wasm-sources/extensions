use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    FilterAnime,
    MgreadAdvancedFilter,
    MeosssAdvancedFilter,
    SangChanhAdvancedFilter,
    FullThumbnails,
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
    #[serde(default = "default_manga_url_directory")]
    pub manga_url_directory: String,
    #[serde(default)]
    pub popular_url_slug: Option<String>,
    #[serde(default = "default_latest_url_slug")]
    pub latest_url_slug: String,
    #[serde(default = "default_author_label")]
    pub author_label: String,
    #[serde(default = "default_artist_label")]
    pub artist_label: String,
    #[serde(default = "default_chapter_prefix")]
    pub chapter_prefix: String,
    #[serde(default = "default_genre_filter_name")]
    pub genre_filter_name: String,
    #[serde(default = "default_all_genres_label")]
    pub all_genres_label: String,
    #[serde(default = "default_alt_title_label")]
    pub alt_title_label: String,
    #[serde(default = "default_site_tz_offset_hours")]
    pub site_tz_offset_hours: i32,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn popular_slug(&self) -> &str {
        self.popular_url_slug
            .as_deref()
            .unwrap_or(&self.manga_url_directory)
    }

    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
}

const fn first_version() -> i32 {
    1
}

fn default_manga_url_directory() -> String {
    "seri".to_owned()
}

fn default_latest_url_slug() -> String {
    "son-guncellemeler".to_owned()
}

fn default_author_label() -> String {
    "Yazar".to_owned()
}

fn default_artist_label() -> String {
    "İllüstratör".to_owned()
}

fn default_chapter_prefix() -> String {
    "Bölüm".to_owned()
}

fn default_genre_filter_name() -> String {
    "Kategoriler".to_owned()
}

fn default_all_genres_label() -> String {
    "Tümü".to_owned()
}

fn default_alt_title_label() -> String {
    "Alternatif Başlık".to_owned()
}

const fn default_site_tz_offset_hours() -> i32 {
    3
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
            source_id("Merlin Scans", "tr", 2),
            4_883_620_005_315_879_682
        );
        assert_eq!(source_id("Manga Ruhu", "tr", 2), 8_370_882_282_338_930_409);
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
        assert_eq!(count, 11);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let merlin = site("merlinscans").unwrap();
        assert_eq!(merlin.id, 4_883_620_005_315_879_682);
        assert_eq!(merlin.manga_url_directory, "seri");
        assert_eq!(merlin.popular_slug(), "seri-siralamasi");
        assert_eq!(merlin.latest_url_slug, "son-guncellenenler");
        assert_eq!(merlin.site_tz_offset_hours, 3);
        assert!(!merlin.custom_base_url);

        let mgread = site("mgreadio").unwrap();
        assert!(mgread.has_quirk(Quirk::FilterAnime));
        assert!(mgread.has_quirk(Quirk::MgreadAdvancedFilter));
        assert_eq!(mgread.site_tz_offset_hours, 7);

        let sangchanh = site("sangchanhteam").unwrap();
        assert!(sangchanh.custom_base_url);
        assert!(sangchanh.has_quirk(Quirk::SangChanhAdvancedFilter));
        assert!(sangchanh.has_quirk(Quirk::FullThumbnails));
    }
}
