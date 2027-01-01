use serde::Deserialize;
use serde::de::{Deserializer, Error as _};

#[derive(Deserialize)]
#[serde(untagged)]
enum Numberish {
    Number(i64),
    Text(String),
}

fn lenient_i64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    match Numberish::deserialize(deserializer)? {
        Numberish::Number(value) => Ok(value),
        Numberish::Text(text) => text.trim().parse::<i64>().map_err(D::Error::custom),
    }
}

fn lenient_i32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
    let value = lenient_i64(deserializer)?;
    i32::try_from(value).map_err(D::Error::custom)
}

fn lenient_option_i64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    match Option::<Numberish>::deserialize(deserializer)? {
        None => Ok(None),
        Some(Numberish::Number(value)) => Ok(Some(value)),
        Some(Numberish::Text(text)) => text
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(D::Error::custom),
    }
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    pub data: Vec<SearchDetails>,
    pub meta: Meta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Meta {
    pub has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchDetails {
    #[serde(deserialize_with = "lenient_i64")]
    pub id: i64,
    pub name: String,
    pub eng_name: Option<String>,
    pub cover_img: String,
    #[expect(
        dead_code,
        reason = "only read by the related-manga list, which the Rust host does not call"
    )]
    pub category: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDetails {
    pub bg_img: Option<String>,
    pub status: Option<String>,
    pub chapters_count: Option<i64>,
    pub total_chapter_count: Option<i64>,
    pub original_url: Option<String>,
    #[serde(deserialize_with = "lenient_i64")]
    pub id: i64,
    pub cover_img: String,
    pub description: String,
    pub translation_status: String,
    pub name: String,
    pub eng_name: Option<String>,
    pub original_name: Option<String>,
    pub genres: Option<Vec<NameList>>,
    pub tags: Option<Vec<NameList>>,
    pub likes_count: Option<i64>,
    pub views_count: Option<i64>,
    pub bookmarks_count: Option<i64>,
    pub writers: Option<Vec<NameList>>,
    pub painters: Option<Vec<NameList>>,
    pub age_limit: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct NameList {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterResponseItem {
    pub views_count: Option<i64>,
    pub likes_count: Option<i64>,
    #[serde(default, deserialize_with = "lenient_option_i64")]
    pub created_at: Option<i64>,
    #[serde(deserialize_with = "lenient_i64")]
    pub id: i64,
    pub name: Option<String>,
    pub pages: Option<Vec<PageItem>>,
    #[serde(default, deserialize_with = "lenient_option_i64")]
    pub title_id: Option<i64>,
    pub publisher: Option<Publisher>,
}

#[derive(Deserialize)]
pub(crate) struct PageItem {
    #[serde(deserialize_with = "lenient_i32")]
    pub order: i32,
    pub content: String,
}

#[derive(Deserialize)]
pub(crate) struct Publisher {
    pub name: Option<String>,
}
