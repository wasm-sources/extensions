use serde::Deserialize;

#[derive(Deserialize)]
pub struct FeedResponse {
    pub feed: FeedContainer,
}

#[derive(Deserialize)]
pub struct FeedContainer {
    pub entry: Option<Vec<FeedEntry>>,
    #[serde(rename = "openSearch$totalResults")]
    pub total_results: Option<ValueContainer>,
}

#[derive(Deserialize)]
pub struct FeedEntry {
    pub content: Option<FeedContent>,
    pub updated: Option<ValueContainer>,
    pub published: Option<ValueContainer>,
    pub link: Option<Vec<FeedLink>>,
    pub category: Option<Vec<FeedCategory>>,
    #[serde(rename = "media$thumbnail")]
    pub thumbnail: Option<FeedThumbnail>,
    #[serde(rename = "thr$total")]
    pub comments_count: Option<ValueContainer>,
    pub id: Option<ValueContainer>,
}

#[derive(Deserialize)]
pub struct FeedContent {
    #[serde(rename = "$t")]
    pub value: Option<String>,
}

#[derive(Deserialize)]
pub struct FeedLink {
    pub rel: Option<String>,
    pub href: Option<String>,
}

#[derive(Deserialize)]
pub struct FeedCategory {
    pub term: Option<String>,
}

#[derive(Deserialize)]
pub struct FeedThumbnail {
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct ValueContainer {
    #[serde(rename = "$t")]
    pub value: Option<String>,
}

#[derive(Deserialize)]
pub struct FeedEntryResponse {
    pub entry: FeedEntry,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesMetadata {
    #[serde(rename = "series_id", default)]
    pub series_id: Option<String>,
    pub title: String,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub status: Option<String>,
    pub description: Option<String>,
    pub cover_image: Option<String>,
    pub tags: Option<Vec<String>>,
    pub alternative_titles: Option<Vec<String>>,
    pub chapters: Option<Vec<SeriesChapter>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesChapter {
    pub number: Option<f64>,
    pub chapter_num: Option<f64>,
    pub title: Option<String>,
    pub chapter_title: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
pub struct WorkerListResponse {
    pub items: Option<Vec<WorkerPost>>,
}

#[derive(Deserialize)]
pub struct WorkerPost {
    pub id: Option<String>,
    pub content: Option<String>,
}

#[derive(Deserialize)]
pub struct NodeChapterContainer {
    pub chapters: Option<Vec<NodeChapter>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeChapter {
    pub number: Option<f64>,
    pub chapter_num: Option<f64>,
    pub images: Option<Vec<NodeImage>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeImage {
    pub id: Option<String>,
    pub data_url: Option<String>,
}

pub struct ChapterItem {
    pub number: f64,
    pub title: Option<String>,
    pub updated_at: Option<String>,
}

pub struct CatalogueEntry {
    pub post_id: String,
    pub title: String,
    pub url: String,
    pub thumbnail_url: Option<String>,
    pub updated_at: i64,
    pub published_at: i64,
    pub comments_count: i32,
    pub status_term: Option<String>,
    #[expect(
        dead_code,
        reason = "read by the genre filter, which has no data until the catalogue is fetched"
    )]
    pub genres: Vec<String>,
}
