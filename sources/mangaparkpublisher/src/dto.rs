use serde::Deserialize;

#[derive(Deserialize)]
pub struct ApiResponse {
    pub data: ApiData,
}

#[derive(Deserialize)]
pub struct ApiData {
    pub chapter: Vec<ApiPageData>,
}

#[derive(Deserialize)]
pub struct ApiPageData {
    pub images: Vec<ApiImage>,
}

#[derive(Deserialize)]
pub struct ApiImage {
    pub path: String,
    pub key: String,
}
