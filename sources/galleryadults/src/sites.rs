use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent flags mirror the site descriptor schema"
)]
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
    pub mirrors: Vec<String>,
    #[serde(default = "default_true")]
    pub supports_latest: bool,
    #[serde(default)]
    pub use_intermediate_search: bool,
    #[serde(default)]
    pub support_advanced_search: bool,
    #[serde(default)]
    pub support_speechless: bool,
    #[serde(default = "default_true")]
    pub supports_filter_fetching: bool,
    #[serde(default)]
    pub parsing_image_page_by_page: bool,
    #[serde(default = "default_popular_selector")]
    pub popular_manga_selector: String,
    #[serde(default = "default_next_page_selector")]
    pub next_page_selector: String,
    #[serde(default = "default_manga_title_selector")]
    pub manga_title_selector: String,
    #[serde(default = "default_manga_url_selector")]
    pub manga_url_selector: String,
    #[serde(default = "default_manga_thumbnail_selector")]
    pub manga_thumbnail_selector: String,
    #[serde(default = "default_manga_detail_info_selector")]
    pub manga_detail_info_selector: String,
    #[serde(default = "default_cover_selector")]
    pub cover_selector: String,
    #[serde(default = "default_thumbnail_selector")]
    pub thumbnail_selector: String,
    #[serde(default = "default_id_prefix_uri")]
    pub id_prefix_uri: String,
    #[serde(default = "default_page_uri")]
    pub page_uri: String,
    #[serde(default = "default_basic_search_key")]
    pub basic_search_key: String,
    #[serde(default = "default_intermediate_search_key")]
    pub intermediate_search_key: String,
    #[serde(default = "default_advanced_search_key")]
    pub advanced_search_key: String,
    #[serde(default = "default_advanced_search_uri")]
    pub advanced_search_uri: String,
    #[serde(default = "default_search_popular_path")]
    pub search_popular_path: String,
    #[serde(default = "default_favorite_path")]
    pub favorite_path: String,
    #[serde(default = "default_pages_request")]
    pub pages_request: String,
    #[serde(default = "default_gallery_id_selector")]
    pub gallery_id_selector: String,
    #[serde(default = "default_load_id_selector")]
    pub load_id_selector: String,
    #[serde(default = "default_load_dir_selector")]
    pub load_dir_selector: String,
    #[serde(default = "default_total_pages_selector")]
    pub total_pages_selector: String,
    #[serde(default = "default_server_selector")]
    pub server_selector: String,
    #[serde(default = "default_server_prefix")]
    pub server_prefix: String,
    pub info_selector: InfoSelector,
    #[serde(default)]
    pub info_tag_name: InfoTagName,
    #[serde(default)]
    pub lang_extractor: LangExtractor,
    #[serde(default = "default_categories")]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub extra_filter_headers: Vec<String>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl Site {
    #[must_use]
    pub fn has_quirk(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    #[must_use]
    pub fn manga_lang(&self) -> &'static str {
        match self.lang.as_str() {
            "en" => "english",
            "ja" => "japanese",
            "zh" => "chinese",
            "ko" => "korean",
            "es" => "spanish",
            "fr" => "french",
            "de" => "german",
            "ru" => "russian",
            _ => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Category {
    pub name: String,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum InfoSelector {
    UlLower,
    Container {
        container: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        direct_child_label: bool,
        #[serde(default)]
        own_text: bool,
        #[serde(default)]
        colon: bool,
        item: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum InfoTagName {
    #[default]
    OwnText,
    ChildOwnText {
        selector: String,
    },
    ChildText {
        selector: String,
        #[serde(default)]
        fallback_own: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum LangExtractor {
    #[default]
    Default,
    HrefLastSegment {
        selector: String,
    },
    AnchorHasChildHref {
        child_selector: String,
    },
    HentaiEra,
    DataLanguagesHentaiFox,
    DataLanguagesNhentaiXxx,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    AsmHentaiPageForm,
    InfoPagesAsmHentai,
    AllowTag404,
    FavoritesGet,
    MangaByIdTrailingSlash,
    InfoPagesHentaiClap,
    TimeHentaiClap,
    PageListHentaiClap,
    NoRandomFilter,
    DataAttrGalleryMeta,
    PopularMultiUsesBasicSearch,
    MultiUsesSearchEndpoint,
    PageUriHentaiFox,
    HentaiFoxQuery,
    HentaiFoxCsrf,
    HentaiFoxSidebar,
    HentaiFoxChapterUrl,
    TimeHentaiFox,
    BrowsePathNew,
    PageUriQueryP,
    SearchPathSlug,
    TotalPagesInfoDiv,
    TimeIsoLocalDate,
    PageListCoverSiblingWebp,
    FiltersHentaiName,
    TotalPagesThumbsGrid,
    PageListHentaiRox,
    DoubleUnescapeTitle,
    OverloadCheck,
    FallbackImageFragment,
    TotalPagesFromInfo,
    TimeTagsDatetime,
    NhentaiToSearch,
    NormalizeReadToG,
    SimpleQuerySearch,
    TimeInfoDatetime,
    EmptyFilters,
    LoginButtonGoLogin,
    ParseJsonFlTh,
}

const fn first_version() -> i32 {
    1
}

const fn default_true() -> bool {
    true
}

fn default_popular_selector() -> String {
    "div.thumb".to_owned()
}

fn default_next_page_selector() -> String {
    ".pagination li.active + li:not(.disabled), a[rel='next']".to_owned()
}

fn default_manga_title_selector() -> String {
    ".caption".to_owned()
}

fn default_manga_url_selector() -> String {
    ".inner_thumb a".to_owned()
}

fn default_manga_thumbnail_selector() -> String {
    ".inner_thumb img".to_owned()
}

fn default_manga_detail_info_selector() -> String {
    ".gallery_top".to_owned()
}

fn default_cover_selector() -> String {
    ".cover img".to_owned()
}

fn default_thumbnail_selector() -> String {
    ".gallery_thumb".to_owned()
}

fn default_id_prefix_uri() -> String {
    "gallery".to_owned()
}

fn default_page_uri() -> String {
    "g".to_owned()
}

fn default_basic_search_key() -> String {
    "q".to_owned()
}

fn default_intermediate_search_key() -> String {
    "key".to_owned()
}

fn default_advanced_search_key() -> String {
    "key".to_owned()
}

fn default_advanced_search_uri() -> String {
    "advsearch".to_owned()
}

fn default_search_popular_path() -> String {
    "popular".to_owned()
}

fn default_favorite_path() -> String {
    "user/fav_pags.php".to_owned()
}

fn default_pages_request() -> String {
    "inc/thumbs_loader.php".to_owned()
}

fn default_gallery_id_selector() -> String {
    "gallery_id".to_owned()
}

fn default_load_id_selector() -> String {
    "load_id".to_owned()
}

fn default_load_dir_selector() -> String {
    "load_dir".to_owned()
}

fn default_total_pages_selector() -> String {
    "load_pages".to_owned()
}

fn default_server_selector() -> String {
    "load_server".to_owned()
}

fn default_server_prefix() -> String {
    "m".to_owned()
}

fn default_categories() -> Vec<Category> {
    vec![
        Category {
            name: "Manga".to_owned(),
            uri: "m".to_owned(),
        },
        Category {
            name: "Doujinshi".to_owned(),
            uri: "d".to_owned(),
        },
        Category {
            name: "Western".to_owned(),
            uri: "w".to_owned(),
        },
        Category {
            name: "Image Set".to_owned(),
            uri: "i".to_owned(),
        },
        Category {
            name: "Artist CG".to_owned(),
            uri: "a".to_owned(),
        },
        Category {
            name: "Game CG".to_owned(),
            uri: "g".to_owned(),
        },
    ]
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
        assert_eq!(source_id("HentaiFox", "en", 1), 7_945_033_982_379_409_892);
        assert_eq!(source_id("HentaiFox", "all", 1), 2_697_587_119_837_846_427);
        assert_eq!(source_id("HentaiZap", "all", 1), 279_262_715_881_564_190);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut files = 0;
        let mut sources = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            files += 1;
            for site in descriptor.sites {
                assert_eq!(
                    site.id,
                    source_id(&site.name, &site.lang, site.version_id),
                    "{} ({})",
                    site.name,
                    site.lang
                );
                sources += 1;
            }
        }
        assert_eq!(files, 12);
        assert!(sources >= 12);
    }
}
