use serde::Deserialize;
use serde_json::Value;

use ext_common::api::SourceError;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowseData {
    pub comics_and_ads: Vec<Value>,
    pub number_of_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowseComic {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub artist_name: Option<String>,
    pub thumbnail_version: Option<i32>,
    pub state: Option<String>,
    pub category: Option<String>,
    pub is_sfw: Option<bool>,
    pub tags: Option<Vec<Tag>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicPageData {
    pub comic: Option<Comic>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comic {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub is_sfw: Option<bool>,
    pub state: Option<String>,
    pub thumbnail_version: Option<i32>,
    pub artist: Option<Artist>,
    pub additional_artists: Option<Vec<Artist>>,
    pub tags: Option<Vec<Tag>>,
    pub pages: Option<Vec<ComicPage>>,
    pub published: Option<i64>,
    #[serde(rename = "previousComic")]
    pub previous: Option<LinkedComic>,
    #[serde(rename = "nextComic")]
    pub next: Option<LinkedComic>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicPage {
    pub token: String,
    pub page_number: i32,
    pub file_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkedComic {
    pub slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Artist {
    pub name: String,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tag {
    pub name: String,
}

#[derive(Deserialize)]
struct DocNode {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    #[serde(default)]
    content: Vec<Self>,
}

impl DocNode {
    fn to_text(&self) -> String {
        match self.kind.as_str() {
            "text" => self.text.clone().unwrap_or_default(),
            "hardBreak" => "\n".to_owned(),
            "paragraph" | "heading" => {
                let mut out: String = self.content.iter().map(Self::to_text).collect();
                out.push('\n');
                out
            }
            _ => self.content.iter().map(Self::to_text).collect(),
        }
    }
}

pub(crate) fn parse_description(description: &str) -> Result<String, SourceError> {
    if description.starts_with('{') {
        let node: DocNode = serde_json::from_str(description)
            .map_err(|error| SourceError::Other(format!("description: {error}")))?;
        Ok(node.to_text().trim().to_owned())
    } else {
        Ok(description.to_owned())
    }
}
