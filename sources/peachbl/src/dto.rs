#[derive(serde::Deserialize)]
pub struct ReaderConfig {
    pub ajax: String,
    pub cid: i64,
}

#[derive(serde::Deserialize)]
pub struct AjaxResponse<T> {
    pub success: bool,
    pub data: T,
}

#[derive(serde::Deserialize)]
pub struct TokenDto {
    pub t: String,
    pub exp: i64,
}

#[derive(serde::Deserialize)]
pub struct ImagesDto {
    #[serde(default)]
    pub urls: Vec<String>,
    pub code: Option<String>,
    pub message: Option<String>,
}
