use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    Base64PageList,
    ChapterRefererForImages,
    WelomaThumbnail,
    ShortLatestUrl,
    ControllerChaptersByMid,
    ControllerPagesListImg,
    SmartlinkCookie,
    DdosKeyChallenge,
    TrimThumbnailSingleQuotes,
    ControllerChaptersBySlug,
    ControllerPagesImagesChap,
    FullListUrlParams,
    NextPageHasHref,
    NihonKuniMangaCard,
    TrimStyleUrlQuotes,
    NihonKuniTitle,
    NihonKuniSlugUrl,
    StripDescriptionBlocks,
    NihonKuniChapters,
    NihonKuniPages,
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
    #[serde(default = "default_request_path")]
    pub request_path: String,
    #[serde(default = "default_popular_sort")]
    pub popular_sort: String,
    #[serde(default = "default_popular_selector")]
    pub popular_selector: String,
    #[serde(default = "default_header_selector")]
    pub header_selector: String,
    #[serde(default = "default_next_page_selector")]
    pub next_page_selector: String,
    #[serde(default = "default_info_selector")]
    pub info_element_selector: String,
    #[serde(default = "default_author_selector")]
    pub author_selector: String,
    #[serde(default = "default_genre_selector")]
    pub genre_selector: String,
    #[serde(default = "default_status_selector")]
    pub status_selector: String,
    #[serde(default = "default_description_selector")]
    pub description_selector: String,
    #[serde(default = "default_thumbnail_selector")]
    pub thumbnail_selector: String,
    #[serde(default = "default_alt_name_selector")]
    pub alt_name_selector: String,
    #[serde(default = "default_alt_name")]
    pub alt_name: String,
    #[serde(default = "default_chapter_list_selector")]
    pub chapter_list_selector: String,
    #[serde(default = "default_chapter_url_selector")]
    pub chapter_url_selector: String,
    #[serde(default = "default_chapter_time_selector")]
    pub chapter_time_selector: String,
    #[serde(default = "default_chapter_name_attr")]
    pub chapter_name_attr: String,
    #[serde(default = "default_page_image_selector")]
    pub page_list_image_selector: String,
    #[serde(default)]
    pub date_value_index: usize,
    #[serde(default = "default_date_word_index")]
    pub date_word_index: usize,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }
}

const fn first_version() -> i32 {
    1
}

const fn default_date_word_index() -> usize {
    1
}

fn default_request_path() -> String {
    "manga-list.html".to_owned()
}

fn default_popular_sort() -> String {
    "sort=views".to_owned()
}

fn default_popular_selector() -> String {
    "div.media, .thumb-item-flow".to_owned()
}

fn default_header_selector() -> String {
    "h3 a, .series-title a".to_owned()
}

fn default_next_page_selector() -> String {
    "div.col-lg-9 button.btn-info, .pagination a:contains(»):not(.disabled)".to_owned()
}

fn default_info_selector() -> String {
    "div.row".to_owned()
}

fn default_author_selector() -> String {
    "li a.btn-info".to_owned()
}

fn default_genre_selector() -> String {
    "li a.btn-danger".to_owned()
}

fn default_status_selector() -> String {
    "li a.btn-success".to_owned()
}

fn default_description_selector() -> String {
    "div.detail .content, div.row ~ div.row:has(h3:first-child) p, .summary-content p".to_owned()
}

fn default_thumbnail_selector() -> String {
    "img.thumbnail".to_owned()
}

fn default_alt_name_selector() -> String {
    "li:contains(Other names)".to_owned()
}

fn default_alt_name() -> String {
    "Alternative Name".to_owned()
}

fn default_chapter_list_selector() -> String {
    "div#list-chapters p, table.table tr, .list-chapters > a".to_owned()
}

fn default_chapter_url_selector() -> String {
    "a".to_owned()
}

fn default_chapter_time_selector() -> String {
    "time, .chapter-time, .publishedDate".to_owned()
}

fn default_chapter_name_attr() -> String {
    "title".to_owned()
}

fn default_page_image_selector() -> String {
    "img.chapter-img".to_owned()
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

    const EXPLICIT_IDS: [(&str, i64); 3] = [
        ("nihonkuni", 3_811_800_324_362_294_701),
        ("rawlh", 7_595_224_096_258_102_519),
        ("welovemangaone", 1_647_179_844_716_143_786),
    ];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("HentaiFox", "ja", 1), 8_640_201_438_684_762_638);
        assert_eq!(source_id("RawINU", "ja", 1), 7_788_489_411_010_171_607);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_expected_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let descriptor = descriptor(&path).unwrap();
            for site in descriptor.sites {
                if let Some((_, expected)) = EXPLICIT_IDS.iter().find(|(s, _)| *s == stem) {
                    assert_eq!(site.id, *expected, "{stem}");
                } else {
                    assert_eq!(
                        site.id,
                        source_id(&site.name, &site.lang, site.version_id),
                        "{stem}"
                    );
                }
                count += 1;
            }
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn descriptors_carry_site_overrides() {
        let rawlh = site("rawlh").unwrap();
        assert_eq!(rawlh.chapter_url_selector, "");
        assert!(rawlh.has(Quirk::Base64PageList));
        assert!(rawlh.has(Quirk::ChapterRefererForImages));
        assert!(rawlh.has(Quirk::WelomaThumbnail));

        let love4u = site("welovemangaone").unwrap();
        assert!(love4u.has(Quirk::ShortLatestUrl));
        assert!(love4u.has(Quirk::ControllerChaptersByMid));
        assert!(love4u.has(Quirk::ControllerPagesListImg));

        let nihonkuni = site("nihonkuni").unwrap();
        assert_eq!(
            nihonkuni.info_element_selector,
            "div.manga-detail-container"
        );
        assert_eq!(nihonkuni.alt_name, "Alternative Name: ");
        assert!(nihonkuni.has(Quirk::NihonKuniChapters));

        let rawinu = site("rawinu").unwrap();
        assert_eq!(rawinu.info_element_selector, "div.card-body div.row");
        assert!(rawinu.has(Quirk::DdosKeyChallenge));
    }
}
