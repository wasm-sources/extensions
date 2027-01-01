use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ApiResponse {
    pub data: ApiData,
}

#[derive(Deserialize)]
pub(crate) struct ApiData {
    pub chapter: Vec<ApiPageData>,
}

#[derive(Deserialize)]
pub(crate) struct ApiPageData {
    pub images: Vec<ApiImage>,
}

#[derive(Deserialize)]
pub(crate) struct ApiImage {
    pub path: String,
    pub key: String,
}
