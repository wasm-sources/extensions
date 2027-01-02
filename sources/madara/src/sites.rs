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
    #[serde(default = "archive_selector")]
    pub archive_selector: String,
    #[serde(default = "search_card_selector")]
    pub search_card_selector: String,
    #[serde(default = "archive_url_selector")]
    pub archive_url_selector: String,
    #[serde(default = "manga_details_selector_title")]
    pub manga_details_selector_title: String,
    #[serde(default = "manga_details_selector_author")]
    pub manga_details_selector_author: String,
    #[serde(default = "manga_details_selector_artist")]
    pub manga_details_selector_artist: String,
    #[serde(default = "manga_details_selector_status")]
    pub manga_details_selector_status: String,
    #[serde(default = "manga_details_selector_description")]
    pub manga_details_selector_description: String,
    #[serde(default = "manga_details_selector_thumbnail")]
    pub manga_details_selector_thumbnail: String,
    #[serde(default = "manga_details_selector_genre")]
    pub manga_details_selector_genre: String,
    #[serde(default = "manga_details_selector_tag")]
    pub manga_details_selector_tag: String,
    #[serde(default = "series_type_selector")]
    pub series_type_selector: String,
    #[serde(default = "alt_name_selector")]
    pub alt_name_selector: String,
    #[serde(default = "chapter_list_selector")]
    pub chapter_list_selector: String,
    #[serde(default = "chapter_url_selector")]
    pub chapter_url_selector: String,
    #[serde(default = "chapter_date_selector")]
    pub chapter_date_selector: String,
    #[serde(default = "page_list_parse_selector")]
    pub page_list_parse_selector: String,
    #[serde(default = "filter_genres_selector")]
    pub filter_genres_selector: String,
    #[serde(default = "next_page_selector")]
    pub next_page_selector: String,
    #[serde(default = "ajax_template")]
    pub ajax_template: String,
    #[serde(default = "chapter_ajax_paginated_param")]
    pub chapter_ajax_paginated_param: String,
    #[serde(default = "manga_sub_string")]
    pub manga_sub_string: String,
    #[serde(default = "genre_directory")]
    pub genre_directory: String,
    #[serde(default = "order_query_parameter")]
    pub order_query_parameter: String,
    #[serde(default = "search_query_parameter")]
    pub search_query_parameter: String,
    #[serde(default = "chapter_date_format")]
    pub chapter_date_format: String,
    #[serde(default = "chapter_date_locale")]
    pub chapter_date_locale: String,

    #[serde(default)]
    pub archive_title_selector: Option<String>,
    #[serde(default)]
    pub chapter_name_selector: Option<String>,
    #[serde(default)]
    pub rate_limit: Option<RateLimit>,
    #[serde(default)]
    pub mirrors: Vec<String>,
    #[serde(default)]
    pub custom_base_url: bool,
    #[serde(default)]
    pub chapter_mode: ChapterMode,
    #[serde(default = "page_size")]
    pub page_size: usize,
    #[serde(default = "enabled")]
    pub supports_post_id: bool,
    #[serde(default = "enabled")]
    pub supports_search_paging: bool,
    #[serde(default = "enabled")]
    pub supports_latest: bool,
    #[serde(default = "enabled")]
    pub supports_filter_fetching: bool,
    #[serde(default = "enabled")]
    pub supports_related_mangas: bool,
    #[serde(default = "enabled")]
    pub filter_non_manga_items: bool,
    #[serde(default = "enabled")]
    pub send_view_count: bool,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
    #[serde(default)]
    pub archive_id_attribute: Option<String>,
    #[serde(default)]
    pub manga_id_selector: Option<String>,
    #[serde(default)]
    pub manga_id_attribute: Option<String>,
    #[serde(default)]
    pub archive_page_parameter: Option<String>,
    #[serde(default)]
    pub home_path: Option<String>,
    #[serde(default)]
    pub popular_order: Option<String>,
    #[serde(default)]
    pub latest_order: Option<String>,
    #[serde(default)]
    pub reader_image_attribute: Option<String>,
    #[serde(default)]
    pub reader_challenge_host: Option<String>,
    #[serde(default)]
    pub archive_path_from_home: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChapterMode {
    #[default]
    MangaPage,
    AdminAjax,
    MangaAjax,
    MangaAjaxPaginated,
    MangaAjaxQuery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quirk {
    RetryHtmlImages,
    FlickrLargeImages,
    MonthDayDates,
    TitleHasTypeSuffix,
    HtmlArchive,
    OriginalThumbnails,
    RateLimited,
    TrimImages,
    AbsoluteImageCandidates,
    ArchiveThumbnailWithoutEio,
    OriginalThumbnailByContext,
    UnsetChapterDates,
    PopularFromHome,
    PostIdFromDataId,
    ReverseChapters,
    RawChaptersByLanguage,
    PortugueseStatusAliases,
    VietnameseOngoingStatus,
    SpanishOneshotAndVideoNotice,
    PremiumChapterPreference,
    WordPressImageUserAgent,
    OnlyFetchOnce,
    PostVerifiedChapter,
    NonceChapterRows,
    PackedImageTiles,
    DriveReader,
    CatalogueViaSearch,
    SearchQueryPage,
    ArchiveNoMemo,
    MediumImageHost,
    UnsupportedReaderCipher,
    AllowMissingArchiveId,
    FullChapterPath,
    AdvancedSearchOnly,
    ArchivePageThreshold,
    BackgroundImages,
    DeduplicateChapterPreference,
    EmbeddedPostId,
    EmptyFilters,
    ExcludeSeriesTypeGenre,
    FilterFromHome,
    FilterFromSearch,
    FilterListingLanguage,
    HighlightSynopsis,
    HomeRedirectMissing,
    HtmlBrowseOnly,
    HttpsImages,
    IgnorePlaceholderImages,
    ImageQualityPreference,
    IsoChapterDates,
    JsonGenreRoutes,
    LanguageArchiveFilters,
    LocalizedArchivePath,
    MatureCookie,
    NoticeForLoginRequired,
    OpenGraphThumbnail,
    OriginalWpfcImage,
    PlainPageImages,
    PlainRatingPrefix,
    PreferLargeStaticCover,
    QueryGenreArchive,
    QueryPageArchive,
    RatedSummaryRows,
    RatingBeforeSynopsis,
    ReadMoreChapters,
    RecommendationArchive,
    SlugArchiveId,
    SmallerProxyImage,
    StandaloneChapterSlugs,
    PrependChapterDirectory,
    AppendReadMoreChapters,
    ChaptersFromSeriesLinks,
    CoverFromNoscriptSrcset,
    DiscoverRedirectedBase,
    IsoDateFallback,
    NormalizeChapterDeeplink,
    UniqueReaderImages,
    StripWwwrootImagePath,
    TagPageFilters,
    UnproxyThumbnail,
    VietnameseChapterTimezone,
    VipEarlyAccess,
    ThaiRelativeDates,
    TopComicPornoDetails,
    WorkCatalogueFilters,
    YearlessChapterDates,
    ParisChapterDates,
    ClassicViewCookie,
    ArchiveTotalCount,
    MhclMathUnlock,
    ProgressiveReaderFallback,
    EncryptedSrcImage,
    AnswerReaderChecks,
    TokenSearch,
    WpComImageRetries,
    ReversedObfuscatedImage,
    SovleImageTiles,
    DataSrcsetImage,
    ComicToMangaPath,
    HebrewStatuses,
    CapibaraDetails,
    RoMangaDetails,
    ThaiVolumePath,
    ManhwaToonsDetails,
    BlazeArchive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RateLimit {
    pub permits: usize,
    pub seconds: u64,
    pub scope: RateScope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RateScope {
    All,
    ExcludeUploads,
    SameHost,
}

const fn first_version() -> i32 {
    1
}
const fn enabled() -> bool {
    true
}
const fn page_size() -> usize {
    25
}

fn archive_selector() -> String {
    "div.page-item-detail, .manga__item, .c-tabs-item__content".to_owned()
}
fn search_card_selector() -> String {
    ".c-tabs-item__content".to_owned()
}
fn archive_url_selector() -> String {
    ".post-title a".to_owned()
}
fn manga_details_selector_title() -> String {
    "div.post-title h3, div.post-title h1, #manga-title > h1".to_owned()
}
fn manga_details_selector_author() -> String {
    "div.author-content > a, div.manga-authors > a".to_owned()
}
fn manga_details_selector_artist() -> String {
    "div.artist-content > a".to_owned()
}
fn manga_details_selector_status() -> String {
    "div.summary-content, div.summary-heading:contains(Status) + div".to_owned()
}
fn manga_details_selector_description() -> String {
    "div.description-summary div.summary__content, div.summary_content div.post-content_item > h5 + div, div.summary_content div.manga-excerpt".to_owned()
}
fn manga_details_selector_thumbnail() -> String {
    "div.summary_image img".to_owned()
}
fn manga_details_selector_genre() -> String {
    "div.genres-content a".to_owned()
}
fn manga_details_selector_tag() -> String {
    "div.tags-content a".to_owned()
}
fn series_type_selector() -> String {
    ".post-content_item:contains(Type) .summary-content".to_owned()
}
fn alt_name_selector() -> String {
    ".post-content_item:contains(Alt) .summary-content".to_owned()
}
fn chapter_list_selector() -> String {
    "li.wp-manga-chapter".to_owned()
}
fn chapter_url_selector() -> String {
    "a".to_owned()
}
fn chapter_date_selector() -> String {
    "span.chapter-release-date".to_owned()
}
fn page_list_parse_selector() -> String {
    "div.page-break, li.blocks-gallery-item, .reading-content .text-left:not(:has(.blocks-gallery-item))".to_owned()
}
fn filter_genres_selector() -> String {
    "div.genres".to_owned()
}
fn next_page_selector() -> String {
    "div.nav-previous, a.nextpostslink, #navigation-ajax".to_owned()
}
fn ajax_template() -> String {
    "madara-core/content/content-archive".to_owned()
}
fn chapter_ajax_paginated_param() -> String {
    "t".to_owned()
}
fn manga_sub_string() -> String {
    "manga".to_owned()
}
fn genre_directory() -> String {
    "manga-genre".to_owned()
}
fn order_query_parameter() -> String {
    "m_orderby".to_owned()
}
fn search_query_parameter() -> String {
    "s".to_owned()
}
fn chapter_date_format() -> String {
    "MMMM d, yyyy".to_owned()
}
fn chapter_date_locale() -> String {
    "en".to_owned()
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
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPLICIT_IDS: [&str; 6] = [
        "brainrotcomics",
        "flowermanga",
        "ghosthentai",
        "yuriverso",
        "noindexscan",
        "mangafree",
    ];

    #[test]
    fn source_ids_match_the_gradle_plugin_formula() {
        assert_eq!(source_id("Comix", "en", 1), 7_537_715_367_149_829_912);
        assert_eq!(source_id("HentaiFox", "ja", 1), 8_640_201_438_684_762_638);
        assert_eq!(source_id("ArbxComix", "ar", 1), 6_405_758_918_736_185_117);
    }

    #[test]
    fn every_descriptor_parses_and_carries_the_computed_id() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
        let mut files = 0;
        let mut sites = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let descriptor = descriptor(&path).unwrap();
            assert!(!descriptor.sites.is_empty(), "{stem}");
            files += 1;
            for site in descriptor.sites {
                if !EXPLICIT_IDS.contains(&stem.as_str()) {
                    assert_eq!(
                        site.id,
                        source_id(&site.name, &site.lang, site.version_id),
                        "{stem} ({})",
                        site.name
                    );
                }
                sites += 1;
            }
        }
        assert_eq!(files, 215);
        assert_eq!(sites, 223);
    }

    #[test]
    fn descriptors_carry_the_gradle_config() {
        let arhentai = site("arhentai").unwrap();
        assert_eq!(arhentai.manga_sub_string, "title");
        assert_eq!(arhentai.chapter_mode, ChapterMode::MangaAjax);
        let ghost = site("ghosthentai").unwrap();
        assert_eq!(ghost.id, 8_123_244_641_427_878_412);
        assert!(ghost.quirks.contains(&Quirk::HtmlArchive));
        assert!(ghost.quirks.contains(&Quirk::UnsetChapterDates));
        let next = site("manhuanext").unwrap();
        assert!(next.quirks.contains(&Quirk::PremiumChapterPreference));
    }
}
