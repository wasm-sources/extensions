use serde::Deserialize;

#[derive(Deserialize)]
pub struct ApiResponse<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub struct PagedResponse<T> {
    pub data: Vec<T>,
    pub meta: PageMeta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageMeta {
    pub page: i32,
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaItem {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub cover_url: Option<String>,
    pub status_id: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaDetails {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub title_alt: Option<String>,
    pub title_original: Option<String>,
    pub synopsis: Option<String>,
    pub cover_url: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub status_id: i32,
    pub origination_name: Option<String>,
    pub demographic_id: Option<i32>,
    pub genres: Vec<Tag>,
    pub tags: Vec<Tag>,
    pub rating_avg: f64,
    pub rating_count: i32,
    pub year_release: Option<i32>,
}

#[derive(Deserialize)]
pub struct Tag {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterItem {
    pub chapter_number: f64,
    pub title: Option<String>,
    pub published_at: Option<String>,
    pub group_names: Option<String>,
}

#[derive(Deserialize)]
pub struct ChapterPages {
    pub pages: Vec<PageImage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageImage {
    pub image_url: String,
}
