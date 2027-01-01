use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct ApiResponse {
    #[serde(default)]
    pub error: bool,
    pub message: Option<String>,
    pub body: Option<Value>,
}

#[derive(Deserialize, Clone, Default)]
pub(crate) struct Illust {
    pub author_details: Option<AuthorDetails>,
    pub comment: Option<String>,
    pub id: Option<String>,
    pub is_ad_container: Option<i64>,
    pub series: Option<SearchSeries>,
    pub tags: Option<Vec<String>>,
    pub title: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub upload_timestamp: Option<i64>,
    pub url: Option<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct AuthorDetails {
    pub user_id: Option<String>,
    pub user_name: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchSeries {
    pub cover_image: Option<Value>,
    pub id: Option<String>,
    pub title: Option<String>,
    pub user_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct IllustDetails {
    pub illust_details: Option<Illust>,
}

#[derive(Deserialize)]
pub(crate) struct IllustsDetails {
    pub illust_details: Option<Vec<Illust>>,
}

#[derive(Deserialize)]
pub(crate) struct Results {
    pub illusts: Option<Vec<Illust>>,
}

#[derive(Deserialize)]
pub(crate) struct Rankings {
    pub ranking: Option<Vec<RankingEntry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RankingEntry {
    pub illust_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDetails {
    pub series: Option<Series>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Series {
    pub caption: Option<String>,
    pub cover_image: Option<Value>,
    pub id: Option<String>,
    pub title: Option<String>,
    pub user_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesContents {
    pub series_contents: Option<Vec<Illust>>,
}

#[derive(Deserialize)]
pub(crate) struct IllustPages {
    pub urls: Option<PageUrls>,
}

#[derive(Deserialize)]
pub(crate) struct PageUrls {
    pub thumb_mini: Option<String>,
    pub small: Option<String>,
    pub regular: Option<String>,
    pub original: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UserInfo {
    pub name: String,
    pub image_big: Option<String>,
    pub comment: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct NextData {
    pub props: NextDataProps,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NextDataProps {
    pub page_props: PageProps,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageProps {
    #[serde(default)]
    pub user_ids: Vec<i64>,
    pub user_data: Option<UserData>,
}

#[derive(Deserialize)]
pub(crate) struct UserData {
    #[serde(default)]
    pub users: std::collections::HashMap<String, UserInfo>,
}

#[must_use]
pub(crate) fn string_of(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    }
}
