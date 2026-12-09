use serde::Deserialize;

#[derive(Deserialize)]
pub struct AlbumsResponse {
    pub html: String,
    #[serde(default, rename = "hasMore")]
    pub has_more: bool,
}
