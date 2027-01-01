use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(default)]
    pub records: std::collections::BTreeMap<String, Vec<Record>>,
    #[serde(default)]
    pub info: std::collections::BTreeMap<String, PageInfo>,
}

#[derive(Deserialize)]
pub(crate) struct PageInfo {
    #[serde(rename = "current_page")]
    pub current_page: i32,
    #[serde(rename = "num_pages")]
    pub num_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct Record {
    pub uuid: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    pub description: Option<String>,
    #[serde(rename = "base_asset_url")]
    pub base_asset_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    pub uuid: String,
    pub title: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    #[serde(rename = "age_rating")]
    pub age_rating: Option<String>,
    #[serde(rename = "base_asset_url")]
    pub base_asset_url: Option<String>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    #[serde(rename = "num_books")]
    pub num_books: std::collections::BTreeMap<String, i64>,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    pub name: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesBooks {
    #[serde(rename = "num_pages")]
    pub num_pages: i32,
    #[serde(default)]
    pub values: Vec<SeriesBook>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesBook {
    pub uuid: String,
    pub slug: Option<String>,
    pub title: Option<String>,
    #[serde(rename = "issue_number")]
    pub issue_number: Option<String>,
    #[serde(rename = "print_release")]
    pub print_release: Option<String>,
    #[serde(rename = "publish_date")]
    pub publish_date: Option<String>,
    #[serde(rename = "release_date")]
    pub release_date: Option<String>,
    #[serde(default)]
    pub authors: Vec<Creator>,
    #[serde(default)]
    pub pencillers: Vec<Creator>,
    #[serde(default, rename = "exclusive_to_plans")]
    pub exclusive_to_plans: Vec<String>,
    #[serde(default, rename = "program_schedule")]
    pub program_schedule: Vec<Schedule>,
}

#[derive(Deserialize)]
pub(crate) struct Book {
    #[serde(rename = "series_uuid")]
    pub series_uuid: String,
}

#[derive(Deserialize)]
pub(crate) struct Claims {
    pub data: ClaimsData,
}

#[derive(Deserialize)]
pub(crate) struct ClaimsData {
    #[serde(rename = "urn:df:clm:premium")]
    pub premium: PremiumClaim,
}

#[derive(Deserialize)]
pub(crate) struct PremiumClaim {
    pub plan: Option<String>,
    #[serde(rename = "user_type")]
    pub user_type: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Schedule {
    #[serde(rename = "start_time")]
    pub start_time: Option<String>,
    #[serde(rename = "end_time")]
    pub end_time: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Vec<String>,
    #[serde(default)]
    pub plan: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct Creator {
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Rights {
    pub rights: RightsInfo,
}

#[derive(Deserialize)]
pub(crate) struct RightsInfo {
    #[serde(rename = "can_read")]
    pub can_read: bool,
    #[serde(default, rename = "hd_available")]
    pub hd_available: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct Download {
    pub uuid: String,
    #[serde(rename = "job_id")]
    pub job_id: String,
    pub format: String,
    #[serde(rename = "num_pages")]
    pub num_pages: i32,
    #[serde(default)]
    pub images: Vec<DownloadImage>,
}

#[derive(Deserialize)]
pub(crate) struct DownloadImage {
    #[serde(rename = "page_number")]
    pub page_number: i32,
    #[serde(rename = "signed_url")]
    pub signed_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseResponse {
    #[serde(rename = "collection_items")]
    pub collection_items: Vec<BrowseCollectionItem>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseCollectionItem {
    pub item: BrowseItem,
}

#[derive(Deserialize)]
pub(crate) struct BrowseItem {
    pub metadata: BrowseMetadata,
}

#[derive(Deserialize)]
pub(crate) struct BrowseMetadata {
    #[serde(rename = "filter_sets")]
    pub filter_sets: std::collections::BTreeMap<String, BrowseFilterSet>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseFilterSet {
    #[serde(rename = "browse_filter_sections")]
    pub browse_filter_sections: Vec<BrowseSection>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseSection {
    pub name: String,
    #[serde(rename = "document_type")]
    pub document_type: Option<String>,
    #[serde(rename = "browse_filters")]
    pub browse_filters: Vec<BrowseFilter>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseFilter {
    pub name: String,
    #[serde(default)]
    pub search: Vec<BrowseSearch>,
}

#[derive(Deserialize)]
pub(crate) struct BrowseSearch {
    #[serde(rename = "filter_key")]
    pub key: String,
    #[serde(rename = "filter_value")]
    pub value: Option<String>,
    #[serde(rename = "filter_type")]
    pub kind: Option<String>,
}

#[derive(Clone)]
pub(crate) struct FilterOption {
    pub name: String,
    pub key: String,
    pub value: String,
}

#[derive(Clone)]
pub(crate) struct FilterSection {
    pub name: String,
    pub options: Vec<FilterOption>,
}
