use std::collections::HashMap;

use serde::Deserialize;

#[derive(Deserialize)]
pub struct Pool {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "post_ids", default)]
    pub post_ids: Vec<i64>,
    #[serde(rename = "is_active")]
    pub is_active: Option<bool>,
    #[serde(rename = "updated_at")]
    pub updated_at: String,
}

#[derive(Deserialize)]
pub struct Post {
    pub id: i64,
    pub flags: Flags,
    pub files: Files,
    #[serde(default)]
    pub tags: HashMap<String, Vec<String>>,
    pub stats: Stats,
    #[serde(rename = "pools", default)]
    pub pool_ids: Vec<i64>,
    #[serde(rename = "created_at")]
    pub created_at: String,
    pub rating: String,
}

#[derive(Deserialize)]
pub struct Stats {
    pub score: Score,
}

#[derive(Deserialize)]
pub struct Score {
    pub total: i64,
}

#[derive(Deserialize)]
pub struct Flags {
    pub deleted: bool,
}

#[derive(Deserialize)]
pub struct Files {
    pub meta: FileMeta,
    pub original: OriginalFile,
    pub preview: ScaledFile,
    pub sample: ScaledFile,
}

#[derive(Deserialize)]
pub struct FileMeta {
    pub ext: String,
}

#[derive(Deserialize)]
pub struct OriginalFile {
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct ScaledFile {
    pub webp: Option<String>,
}

#[derive(Deserialize)]
pub struct UserMeResponse {
    #[serde(rename = "blacklisted_tags")]
    blacklisted_tags: Option<String>,
    user: Option<UserMeData>,
}

impl UserMeResponse {
    #[must_use]
    pub fn blocked_tags(&self) -> Option<&str> {
        self.blacklisted_tags.as_deref().or_else(|| {
            self.user
                .as_ref()
                .and_then(|user| user.blocked_tags.as_deref())
        })
    }
}

#[derive(Deserialize)]
pub struct UserMeData {
    #[serde(rename = "blacklisted_tags")]
    blocked_tags: Option<String>,
}
