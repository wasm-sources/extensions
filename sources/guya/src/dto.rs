use indexmap::IndexMap;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct SeriesDto {
    pub slug: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub last_updated: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SeriesDetailsDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    pub groups: IndexMap<String, String>,
    pub chapters: IndexMap<String, ChapterDto>,
    #[serde(default)]
    pub preferred_sort: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChapterDto {
    pub title: String,
    pub folder: String,
    pub groups: IndexMap<String, Vec<String>>,
    #[serde(default)]
    pub release_date: Option<IndexMap<String, i64>>,
    #[serde(default)]
    pub preferred_sort: Option<Vec<String>>,
}
