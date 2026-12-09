use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogMore {
    pub html: String,
    pub has_more: bool,
}

#[derive(Deserialize)]
pub struct MediaSource {
    pub url: String,
}

#[derive(Deserialize)]
pub struct VerificationResult {
    pub ok: Option<bool>,
}

#[derive(Serialize)]
pub struct Verification<'a> {
    pub token: &'a str,
    pub elapsed_ms: i32,
    pub moves: i32,
    pub progress: i32,
}
