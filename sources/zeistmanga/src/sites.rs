use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[expect(
    clippy::struct_excessive_bools,
    reason = "descriptor mirrors the Kotlin theme's boolean configuration flags"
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
    #[serde(default = "popular_manga_selector")]
    pub popular_manga_selector: String,
    #[serde(default = "popular_manga_selector_title")]
    pub popular_manga_selector_title: String,
    #[serde(default = "popular_manga_selector_url")]
    pub popular_manga_selector_url: String,
    #[serde(default = "manga_details_selector")]
    pub manga_details_selector: String,
    #[serde(default = "manga_details_selector_thumbnail")]
    pub manga_details_selector_thumbnail: String,
    #[serde(default = "manga_details_selector_description")]
    pub manga_details_selector_description: String,
    #[serde(default = "manga_details_selector_genres")]
    pub manga_details_selector_genres: String,
    #[serde(default = "manga_details_selector_author")]
    pub manga_details_selector_author: String,
    #[serde(default = "manga_details_selector_artist")]
    pub manga_details_selector_artist: String,
    #[serde(default = "manga_details_selector_alt_name")]
    pub manga_details_selector_alt_name: String,
    #[serde(default = "manga_details_selector_status")]
    pub manga_details_selector_status: String,
    #[serde(default = "manga_details_selector_info")]
    pub manga_details_selector_info: String,
    #[serde(default = "manga_details_selector_info_title")]
    pub manga_details_selector_info_title: String,
    #[serde(default = "manga_details_selector_info_description")]
    pub manga_details_selector_info_description: String,
    #[serde(default = "chapter_category")]
    pub chapter_category: String,
    #[serde(default)]
    pub prefer_chapter_updated_date: bool,
    #[serde(default = "enabled")]
    pub supports_chapter_feed: bool,
    #[serde(default)]
    pub use_new_chapter_feed: bool,
    #[serde(default)]
    pub use_old_chapter_feed: bool,
    #[serde(default = "script_selector")]
    pub script_selector: String,
    #[serde(default = "page_list_selector")]
    pub page_list_selector: String,
    #[serde(default)]
    pub has_filters: bool,
    #[serde(default = "enabled")]
    pub has_status_filter: bool,
    #[serde(default = "enabled")]
    pub has_type_filter: bool,
    #[serde(default = "enabled")]
    pub has_language_filter: bool,
    #[serde(default = "enabled")]
    pub has_genre_filter: bool,
    #[serde(default = "enabled")]
    pub supports_latest: bool,
    #[serde(default = "chapter_feed_regex")]
    pub chapter_feed_regex: String,
    #[serde(default = "status_selector_list")]
    pub status_selector_list: Vec<String>,
    #[serde(default = "author_selector_list")]
    pub author_selector_list: Vec<String>,
    #[serde(default = "artis_selector_list")]
    pub artis_selector_list: Vec<String>,
    #[serde(default = "status_on_going_list")]
    pub status_on_going_list: Vec<String>,
    #[serde(default = "status_completed_list")]
    pub status_completed_list: Vec<String>,
    #[serde(default = "status_hiatus_list")]
    pub status_hiatus_list: Vec<String>,
    #[serde(default = "status_cancelled_list")]
    pub status_cancelled_list: Vec<String>,
    #[serde(default = "status_dropped_list")]
    pub status_dropped_list: Vec<String>,
    #[serde(default = "included_categories")]
    pub included_categories: Vec<String>,
    #[serde(default = "genres")]
    pub genres: Vec<String>,
    #[serde(default)]
    pub genre_options: Option<Vec<[String; 2]>>,
    #[serde(default)]
    pub excluded_categories: Vec<String>,
    #[serde(default)]
    pub status_options: Option<Vec<[String; 2]>>,
    #[serde(default)]
    pub type_options: Option<Vec<[String; 2]>>,
    #[serde(default)]
    pub requests_per_period: usize,
    #[serde(default = "rate_limit_period_ms")]
    pub rate_limit_period_ms: u64,
    #[serde(default)]
    pub rate_limit_same_host: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    AesirChapterLabel,
    SnscoeurDetails,
    SoloScanlator,
    AesirLinks,
    ChapterDataLabel,
    DecodeChapterFeed,
    DirectChapterLabel,
    FallbackChapterLabel,
    FeedPages,
    HibonFeed,
    HomoFeed,
    HtmlKeywordSearch,
    IniOtakuCovers,
    IniOtakuDetails,
    IniOtakuLinks,
    IniOtakuPages,
    JenFeed,
    LightsaberDetails,
    LightsaberLinks,
    LinkedPopularCards,
    ReaderEmbeddedHtml,
    ReaderTextarea,
    ResizePopularCover,
    ReuoDetails,
    ReverseDetails,
    ScriptPageUrls,
    ScriptProjectLabel,
    SkipPreviewPages,
    TurkishMetaDetails,
    YokaiChapters,
}

const fn first_version() -> i32 {
    1
}
const fn enabled() -> bool {
    true
}
const fn rate_limit_period_ms() -> u64 {
    1000
}

impl Site {
    pub(crate) fn has(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    pub(crate) fn excluded_categories(&self) -> impl Iterator<Item = &str> {
        ["Anime", "Novel", "Novela", self.chapter_category.as_str()]
            .into_iter()
            .chain(self.excluded_categories.iter().map(String::as_str))
    }
}

fn popular_manga_selector() -> String {
    "div.PopularPosts div.grid > figure".to_owned()
}

fn popular_manga_selector_title() -> String {
    "figcaption > a".to_owned()
}

fn popular_manga_selector_url() -> String {
    "figcaption > a".to_owned()
}

fn manga_details_selector() -> String {
    ".grid.gtc-235fr".to_owned()
}

fn manga_details_selector_thumbnail() -> String {
    "img".to_owned()
}

fn manga_details_selector_description() -> String {
    "#synopsis".to_owned()
}

fn manga_details_selector_genres() -> String {
    "div.mt-15 > a[rel=tag]".to_owned()
}

fn manga_details_selector_author() -> String {
    "span#author".to_owned()
}

fn manga_details_selector_artist() -> String {
    "span#artist".to_owned()
}

fn manga_details_selector_alt_name() -> String {
    "header > p".to_owned()
}

fn manga_details_selector_status() -> String {
    "span[data-status]".to_owned()
}

fn manga_details_selector_info() -> String {
    ".y6x11p".to_owned()
}

fn manga_details_selector_info_title() -> String {
    "strong".to_owned()
}

fn manga_details_selector_info_description() -> String {
    "span.dt".to_owned()
}

fn chapter_category() -> String {
    "Chapter".to_owned()
}

fn script_selector() -> String {
    "#clwd > script".to_owned()
}

fn page_list_selector() -> String {
    "div.check-box div.separator".to_owned()
}

fn chapter_feed_regex() -> String {
    "clwd\\.run\\([\"'](.*?)[\"']\\)".to_owned()
}

fn status_selector_list() -> Vec<String> {
    ["Status", "Estado", "الحالة"].map(str::to_owned).to_vec()
}

fn author_selector_list() -> Vec<String> {
    ["Author", "Autor", "Mangaka", "الكاتب", "Yazar"]
        .map(str::to_owned)
        .to_vec()
}

fn artis_selector_list() -> Vec<String> {
    ["Artist", "Artista", "الرسام", "Çizer"]
        .map(str::to_owned)
        .to_vec()
}

fn status_on_going_list() -> Vec<String> {
    [
        "ongoing",
        "en curso",
        "en emisión",
        "em lançamento",
        "activo",
        "ativo",
        "lançando",
        "مستمر",
        "مستمرة",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn status_completed_list() -> Vec<String> {
    ["completed", "completo", "finalizado", "مكتمل", "مكتملة"]
        .map(str::to_owned)
        .to_vec()
}

fn status_hiatus_list() -> Vec<String> {
    ["hiatus", "pausado"].map(str::to_owned).to_vec()
}

fn status_cancelled_list() -> Vec<String> {
    ["cancelled", "cancelado"].map(str::to_owned).to_vec()
}

fn status_dropped_list() -> Vec<String> {
    ["dropped", "dropado", "abandonado"]
        .map(str::to_owned)
        .to_vec()
}

fn included_categories() -> Vec<String> {
    [
        "Series",
        "Manga",
        "Manhwa",
        "Manhua",
        "Doujinshi",
        "Web Novel (JP)",
        "Web Novel (KR)",
        "Web Novel (CN)",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn genres() -> Vec<String> {
    [
        "Action",
        "Adventure",
        "Comedy",
        "Crime",
        "Drama",
        "Ecchi",
        "Fantasy",
        "Harem",
        "Historical",
        "Horror",
        "Isekai",
        "Josei",
        "Magic",
        "Martial Arts",
        "Medical",
        "Military",
        "Music",
        "Mystery",
        "One Shot",
        "Police",
        "Psychological",
        "Reincarnation",
        "Revenge",
        "Romance",
        "School Life",
        "Sci-Fi",
        "Seinen",
        "Shounen",
        "Slice of Life",
        "Sports",
        "Supernatural",
        "Survival",
        "Thriller",
        "Time Travel",
        "Tragedy",
        "Vampire",
    ]
    .map(str::to_owned)
    .to_vec()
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
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let descriptor = descriptor(&entry.unwrap().path()).unwrap();
            count += 1;
            for site in descriptor.sites {
                assert_eq!(
                    site.id,
                    source_id(&site.name, &site.lang, site.version_id),
                    "{}",
                    site.name
                );
            }
        }
        assert_eq!(count, 36);
    }

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Manhatok", "ar", 1), 743_599_002_989_616_408);
        assert_eq!(
            source_id("Duo Scans", "pt-BR", 1),
            5_738_568_067_614_123_099
        );
        assert_eq!(
            source_id("MurimScan", "en", 2),
            site("murimscan").unwrap().id
        );
    }
}
