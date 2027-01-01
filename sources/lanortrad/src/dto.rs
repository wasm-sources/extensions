use ext_common::api::SManga;
use serde::Deserialize;

use crate::parse::{BASE_URL, status_code, strip_prefix_slash};

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, rename = "type")]
    pub series_type: String,
    #[serde(default, rename = "lastUpdate")]
    pub last_update: String,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub artist: String,
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let thumbnail_url = if self.cover.starts_with("http") {
            self.cover.clone()
        } else {
            format!("{BASE_URL}/{}", strip_prefix_slash(&self.cover))
        };
        let genre = self
            .genres
            .iter()
            .filter(|genre| *genre != "Collaboration")
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(thumbnail_url),
            artist: Some(self.artist.clone()),
            author: Some(self.author.clone()),
            description: Some(self.description.clone()),
            genre: Some(genre),
            status: status_code(&self.status),
            ..SManga::default()
        }
    }
}
