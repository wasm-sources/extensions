use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogMore {
    pub html: String,
    pub has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct MediaSource {
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct VerificationResult {
    pub ok: Option<bool>,
}

#[derive(Serialize)]
pub(crate) struct Verification<'a> {
    pub token: &'a str,
    pub elapsed_ms: i32,
    pub moves: i32,
    pub progress: i32,
}
