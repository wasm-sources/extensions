use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct SeriesCard {
    pub slug: String,
    pub title: String,
    pub cover: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    pub slug: String,
    pub title: String,
    pub alt_titles: Vec<String>,
    pub cover: Option<String>,
    pub synopsis: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub genres: Vec<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub status: Option<String>,
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub slug: String,
    pub number: f32,
    pub released_at: Option<String>,
    pub translated_at: Option<String>,
    pub langs: Vec<String>,
}

#[derive(Deserialize)]
pub struct ReaderChapter {
    pub pages: Vec<ReaderPage>,
}

#[derive(Deserialize)]
pub struct ReaderPage {
    pub url: String,
    pub width: f64,
    pub height: f64,
    pub text: HashMap<String, String>,
}

#[derive(Serialize)]
pub struct PageOverlay {
    pub width: f64,
    pub height: f64,
    pub svg: String,
}
