use std::path::Path;

use ext_common::api::Descriptor;
use md5::{Digest, Md5};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors Kotlin MangaThemesia boolean configuration flags"
)]
pub struct Site {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default = "first_version")]
    pub version_id: i32,
    #[serde(default = "manga_directory")]
    pub manga_url_directory: String,
    #[serde(default = "date_pattern")]
    pub date_pattern: String,
    #[serde(default = "project_path")]
    pub project_page_string: String,
    #[serde(default)]
    pub has_project_page: bool,
    #[serde(default = "yes")]
    pub supports_latest: bool,
    #[serde(default = "yes")]
    pub supports_filter_fetching: bool,
    #[serde(default = "yes")]
    pub send_view_count: bool,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub base_url_lookup: Option<BaseUrlLookup>,
    #[serde(default)]
    pub rate_limit: Option<RateLimit>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default = "list_selector")]
    pub search_manga_selector: String,
    #[serde(default = "next_selector")]
    pub search_manga_next_page_selector: Option<String>,
    #[serde(default = "details_selector")]
    pub series_details_selector: String,
    #[serde(default = "title_selector")]
    pub series_title_selector: String,
    #[serde(default)]
    pub series_artist_selector: Option<String>,
    #[serde(default)]
    pub series_author_selector: Option<String>,
    #[serde(default = "description_selector")]
    pub series_description_selector: String,
    #[serde(default)]
    pub series_alt_name_selector: Option<String>,
    #[serde(default)]
    pub series_genre_selector: Option<String>,
    #[serde(default)]
    pub series_type_selector: Option<String>,
    #[serde(default)]
    pub series_status_selector: Option<String>,
    #[serde(default = "thumbnail_selector")]
    pub series_thumbnail_selector: String,
    #[serde(default)]
    pub alt_name_prefix: Option<String>,
    #[serde(default = "chapter_selector")]
    pub chapter_list_selector: String,
    #[serde(default = "page_selector")]
    pub page_selector: String,
    #[serde(default)]
    pub list_url: Option<String>,
    #[serde(default = "alt_list_selector")]
    pub list_selector: String,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseUrlLookup {
    pub url: String,
    #[serde(default)]
    pub selector: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RateLimit {
    pub requests: u32,
    pub seconds: u64,
    #[serde(default)]
    pub same_host_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    AdvancedSearch,
    HomepageBrowseSections,
    OmitAuthorYearFilters,
    RootQuerySearch,
    RootTextQuerySearch,
    CatalogQuerySearch,
    PagedTextSearch,
    ProjectPathPagination,
    SearchPathAndGenreLinks,
    ExactSpanishStatus,
    RefreshReaderImageTokens,
    PackedReader,
    ScriptLockedChapters,
    SameDomainDeeplinks,
    EncodedChapterPost,
    SucuriChallengeError,
    OctetStreamJpeg,
    AreaChapterApi,
    AreaChapterFields,
    AthreaPublishingStatus,
    ComicAsuraCards,
    EvaPaidChapters,
    FlashReverseChapters,
    ImageAccept,
    KomikindoThumbnail,
    LavaChapterFields,
    LavaPaidChapters,
    MiauScan,
    MihentaiFilters,
    NoReferer,
    OriginalSrc,
    PaidChapters,
    PreferPostImage,
    RaindropChapterOrder,
    RemoveBatchDescription,
    RemoveComments,
    StrayLoginImage,
    SummerToon,
    SushiSearch,
    ThunderChapterLock,
    KoreliPaidChapters,
    TitleFromCard,
    VariableSlug,
    LagoonCatalogue,
    LectorHentaiListing,
    LectorHentaiDetails,
    LectorHentaiChapter,
    HijalaPairedPages,
    TitleOrderBrowse,
    LiveSearchNonce,
    EmptyFilterList,
    DataFullTextAltNames,
    CoverImageTitle,
    ChapterNumberFields,
    NyraxManga,
    Manraku,
    LetheScans,
}

const fn first_version() -> i32 {
    1
}
const fn yes() -> bool {
    true
}

fn manga_directory() -> String {
    "/manga".to_owned()
}
fn date_pattern() -> String {
    "MMMM d, yyyy".to_owned()
}
fn project_path() -> String {
    "/project".to_owned()
}
fn list_selector() -> String {
    ".utao .uta .imgu, .listupd .bs .bsx, .listo .bs .bsx".to_owned()
}
#[expect(clippy::unnecessary_wraps, reason = "serde default for Option<String>")]
fn next_selector() -> Option<String> {
    Some("div.pagination .next, div.hpage .r".to_owned())
}
fn details_selector() -> String {
    "div.bigcontent, div.animefull, div.main-info, div.postbody".to_owned()
}
fn title_selector() -> String {
    ".entry-title, .ts-breadcrumb li:last-child span".to_owned()
}
fn description_selector() -> String {
    ".desc, .entry-content[itemprop=description]".to_owned()
}
fn thumbnail_selector() -> String {
    ".infomanga > div[itemprop=image] img, .thumb img".to_owned()
}
fn chapter_selector() -> String {
    "div.bxcl li, div.cl li, #chapterlist li, ul li:has(div.chbox):has(div.eph-num)".to_owned()
}
fn page_selector() -> String {
    "div#readerarea img".to_owned()
}
fn alt_list_selector() -> String {
    "div#content div.soralist ul li a.series".to_owned()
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
impl Site {
    pub(crate) fn has(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    pub(crate) fn has_paid_chapters(&self) -> bool {
        [
            Quirk::PaidChapters,
            Quirk::EvaPaidChapters,
            Quirk::LavaPaidChapters,
            Quirk::KoreliPaidChapters,
        ]
        .into_iter()
        .any(|quirk| self.has(quirk))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPLICIT_IDS: &[(&str, i64)] = &[
        ("erosscans", 1_124_131_000_360_667_434),
        ("komikstation", 6_148_605_743_576_635_261),
        ("lavascans", 3_209_001_028_102_012_989),
        ("ngomik", 5_360_960_267_485_387_879),
        ("violetscans", 9_079_184_529_211_162_476),
        ("walpurgisscan", 6_566_957_355_096_372_149),
        ("izanamiscans", 831_567_442_922_111_170),
    ];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("HentaiFox", "ja", 1), 8_640_201_438_684_762_638);
        assert_eq!(source_id("Comix", "en", 2), source_id("comix", "en", 2));
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_expected_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut files = 0;
        let mut sites = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let descriptor = descriptor(&path).unwrap();
            files += 1;
            for site in descriptor.sites {
                let expected = EXPLICIT_IDS
                    .iter()
                    .find_map(|(name, id)| (*name == stem).then_some(*id))
                    .unwrap_or_else(|| source_id(&site.name, &site.lang, site.version_id));
                assert_eq!(site.id, expected, "{stem} ({}/{})", site.name, site.lang);
                sites += 1;
            }
        }
        assert_eq!(files, 112);
        assert_eq!(sites, 113);
    }

    #[test]
    fn descriptors_carry_site_overrides() {
        let arabtaku = site("arabtaku").unwrap();
        assert_eq!(arabtaku.lang, "ar");
        assert_eq!(arabtaku.manga_url_directory, "/manga");
        let shijie = site("shijiescans").unwrap();
        assert_eq!(shijie.lang, "tr");
        assert_eq!(shijie.manga_url_directory, "/seri");
    }
}
