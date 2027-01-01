use ext_common::api::{SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

use crate::BASE_URL;

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    slug: String,
    title: String,
    cover: String,
}

impl SearchDto {
    pub(crate) fn to_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: Some(format!("{BASE_URL}{}", self.cover)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}
