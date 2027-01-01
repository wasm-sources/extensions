use ext_common::api::{SManga, UpdateStrategy};
use serde::{Deserialize, Serialize};
use serde_json::Map;

use crate::html::url_without_domain;

#[derive(Serialize)]
pub(crate) struct BrowsePayload<'a> {
    #[serde(rename = "appId")]
    pub app_id: &'a str,
    #[serde(rename = "keyword", skip_serializing_if = "Option::is_none")]
    pub query: Option<&'a str>,
    pub lang: &'a str,
    #[serde(rename = "lc_type")]
    pub kind: &'a str,
    pub page: String,
    #[serde(rename = "page_size")]
    pub size: String,
    pub secret: &'a str,
}

#[derive(Deserialize)]
pub(crate) struct BrowseResponse {
    #[serde(default)]
    pub list: Option<Vec<MangaItem>>,
}

#[derive(Deserialize)]
pub(crate) struct MangaItem {
    pub url: String,
    pub name: String,
    pub cover: String,
}

impl MangaItem {
    pub(crate) fn into_manga(self) -> SManga {
        SManga {
            url: url_without_domain(&self.url),
            title: Some(self.name),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: Some(self.cover),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}
