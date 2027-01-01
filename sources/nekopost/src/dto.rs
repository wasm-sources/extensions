use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub(crate) struct PagingInfo {
    #[serde(rename = "pageNo")]
    pub page_no: i32,
    #[serde(rename = "pageSize")]
    pub page_size: i32,
}

#[derive(Serialize)]
pub(crate) struct UpdatesRequest<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
    pub paging: PagingInfo,
}

#[derive(Serialize)]
pub(crate) struct SearchRequest<'a> {
    pub keyword: &'a str,
    pub status: i32,
    pub paging: PagingInfo,
}

#[derive(Serialize)]
pub(crate) struct ProjectRequest {
    pub pid: i32,
}

#[derive(Serialize)]
pub(crate) struct ChapterInfoRequest {
    #[serde(rename = "p")]
    pub project_id: i32,
    #[serde(rename = "c")]
    pub chapter_id: i32,
}

#[derive(Deserialize)]
pub(crate) struct RawLatestChapterList {
    #[serde(rename = "listChapter")]
    pub list_chapter: Option<Vec<RawLatestChapter>>,
}

#[derive(Deserialize)]
pub(crate) struct RawLatestChapter {
    pub pid: i32,
    #[serde(rename = "projectName")]
    pub project_name: String,
    #[serde(rename = "coverVersion")]
    pub cover_version: i32,
    pub status: String,
}

#[derive(Deserialize)]
pub(crate) struct RawProjectSearchSummaryList {
    #[serde(rename = "listProject")]
    pub list_project: Option<Vec<RawProjectSearchSummary>>,
}

#[derive(Deserialize)]
pub(crate) struct RawProjectSearchSummary {
    pub pid: i32,
    #[serde(rename = "projectName")]
    pub project_name: String,
    pub status: i32,
    #[serde(rename = "projectType")]
    pub project_type: String,
    #[serde(rename = "coverVersion")]
    pub cover_version: i32,
}

#[derive(Deserialize)]
pub(crate) struct RawProjectInfo {
    #[serde(rename = "projectInfo")]
    pub info: Option<RawProjectInfoData>,
}

#[derive(Deserialize)]
pub(crate) struct RawProjectInfoData {
    #[serde(rename = "Project")]
    pub project: RawProject,
    #[serde(rename = "ListCate")]
    pub category: Option<Vec<RawProjectCategory>>,
    #[serde(rename = "ListChapter")]
    pub chapter: Option<Vec<RawProjectChapter>>,
}

#[derive(Deserialize)]
#[expect(dead_code, reason = "the original DTO parses it without using it")]
pub(crate) struct RawProject {
    #[serde(rename = "pid")]
    pub project_id: i32,
    #[serde(rename = "projectName")]
    pub project_name: String,
    #[serde(rename = "aliasName")]
    pub alias_name: String,
    pub website: String,
    #[serde(rename = "authorName")]
    pub author_name: String,
    #[serde(rename = "artistName")]
    pub artist_name: String,
    pub info: String,
    pub status: i32,
    #[serde(rename = "flgMature")]
    pub flg_mature: String,
    #[serde(rename = "releaseDate")]
    pub release_date: RawValidString,
}

#[derive(Deserialize)]
pub(crate) struct RawProjectCategory {
    #[serde(rename = "CateName")]
    pub category_name: String,
}

#[derive(Deserialize)]
pub(crate) struct RawProjectChapter {
    #[serde(rename = "ChapterID")]
    pub chapter_id: i32,
    #[serde(rename = "ChapterNo")]
    pub chapter_no: String,
    #[serde(rename = "ChapterName")]
    pub chapter_name: String,
    #[serde(rename = "PublishDate")]
    pub publish_date: RawValidString,
    #[serde(rename = "ProviderName")]
    pub provider_name: String,
}

#[derive(Deserialize)]
pub(crate) struct RawValidString {
    #[serde(rename = "String")]
    pub value: String,
}

#[derive(Deserialize)]
pub(crate) struct RawChapterInfo {
    #[serde(rename = "pageItem")]
    pub page_item: Vec<RawPageItem>,
}

#[derive(Deserialize)]
pub(crate) struct RawPageItem {
    #[serde(rename = "pageName")]
    pub page_name: String,
    #[serde(rename = "pageNo", deserialize_with = "lenient_i32")]
    pub page_no: i32,
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "serde requires a Result from a deserialize_with function"
)]
fn lenient_i32<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer).unwrap_or_default();
    Ok(match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .unwrap_or(0),
        serde_json::Value::String(text) => text.trim().parse().unwrap_or(0),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => 0,
    })
}
