use std::collections::HashMap;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

use crate::date::parse_instant;

pub(crate) type LocalizedStrings = HashMap<String, String>;

#[derive(Deserialize)]
pub(crate) struct MangaListResponse {
    pub data: Vec<MangaDto>,
    pub total: i32,
    pub offset: i32,
    pub limit: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailResponse {
    pub data: MangaDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub id: String,
    pub attributes: MangaAttributes,
    #[serde(default)]
    pub relationships: Vec<RelationshipDto>,
}

pub(crate) fn preferred(values: &LocalizedStrings) -> String {
    values
        .get("vi")
        .or_else(|| values.get("en"))
        .or_else(|| values.values().next())
        .cloned()
        .unwrap_or_default()
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, api_url: &str) -> SManga {
        SManga {
            url: format!("/manga/{}", self.id),
            title: Some(preferred(&self.attributes.title)),
            thumbnail_url: self.cover_file_name(api_url),
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::default(),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_detailed_smanga(&self, api_url: &str, existing_url: &str) -> SManga {
        let mut description = String::new();
        let mut alt_titles: Vec<String> = self
            .attributes
            .alt_titles
            .iter()
            .map(preferred)
            .filter(|title| !title.trim().is_empty())
            .collect();
        let mut seen: Vec<String> = Vec::new();
        alt_titles.retain(|title| {
            let fresh = !seen.contains(title);
            if fresh {
                seen.push(title.clone());
            }
            fresh
        });
        if !alt_titles.is_empty() {
            description.push_str("Tên khác: ");
            description.push_str(&alt_titles.join("; "));
            description.push_str("\n\n");
        }
        if let Some(text) = &self.attributes.description {
            description.push_str(&preferred(text));
        }
        let genre: Vec<String> = self
            .attributes
            .tags
            .iter()
            .filter_map(|tag| {
                tag.attributes
                    .name
                    .get("en")
                    .or_else(|| tag.attributes.name.get("vi"))
                    .cloned()
            })
            .collect();
        SManga {
            url: existing_url.to_owned(),
            title: Some(preferred(&self.attributes.title)),
            thumbnail_url: self.cover_file_name(api_url),
            artist: self.names("artist"),
            author: self.names("author"),
            description: Some(description).filter(|text| !text.trim().is_empty()),
            genre: Some(genre.join(", ")),
            status: match self.attributes.status.as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                Some("cancelled") => 5,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::default(),
            ..Default::default()
        }
    }

    fn cover_file_name(&self, api_url: &str) -> Option<String> {
        let file_name = self
            .relationships
            .iter()
            .find(|relationship| relationship.kind == "cover_art")
            .and_then(|relationship| relationship.attributes.as_ref())
            .and_then(|attributes| attributes.file_name.clone())?;
        Some(if file_name.starts_with("http") {
            file_name
        } else {
            format!("{api_url}/covers/{}/{}", self.id, file_name)
        })
    }

    fn names(&self, kind: &str) -> Option<String> {
        let mut names: Vec<String> = Vec::new();
        for relationship in self
            .relationships
            .iter()
            .filter(|relationship| relationship.kind == kind)
        {
            let name = relationship
                .attributes
                .as_ref()
                .and_then(|attributes| attributes.name.clone());
            if let Some(name) = name
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        Some(names.join(", ")).filter(|joined| !joined.is_empty())
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaAttributes {
    pub title: LocalizedStrings,
    #[serde(rename = "altTitles", default)]
    pub alt_titles: Vec<LocalizedStrings>,
    pub description: Option<LocalizedStrings>,
    pub status: Option<String>,
    #[serde(default)]
    pub tags: Vec<TagDto>,
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    pub attributes: TagAttributes,
}

#[derive(Deserialize)]
pub(crate) struct TagAttributes {
    pub name: LocalizedStrings,
    #[expect(
        dead_code,
        reason = "the original groups tags by this field without a trait hook"
    )]
    pub group: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RelationshipDto {
    #[expect(dead_code, reason = "the original resolves deeplinks with it")]
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub attributes: Option<RelationshipAttributes>,
}

#[derive(Deserialize)]
pub(crate) struct RelationshipAttributes {
    #[serde(rename = "fileName")]
    pub file_name: Option<String>,
    pub name: Option<String>,
    pub username: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    pub data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: String,
    pub attributes: ChapterAttributes,
    #[serde(default)]
    pub relationships: Vec<RelationshipDto>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self) -> SChapter {
        let number = self
            .attributes
            .chapter
            .as_deref()
            .filter(|number| !number.trim().is_empty() && *number != "null");
        let title = self
            .attributes
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty() && *title != "null");
        let name = match (number, title) {
            (Some(number), Some(title)) => format!("Chương {number}: {title}"),
            (Some(number), None) => format!("Chương {number}"),
            (None, Some(title)) => title.to_owned(),
            (None, None) => "Chương".to_owned(),
        };
        SChapter {
            url: format!("/at-home/server/{}", self.id),
            name,
            chapter_number: number
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: self.uploader_name(),
            date_upload: parse_instant(self.attributes.publish_at.as_deref()),
            memo: Map::default(),
            ..Default::default()
        }
    }

    fn uploader_name(&self) -> Option<String> {
        let mut name = self
            .relationships
            .iter()
            .find(|relationship| relationship.kind == "scanlation_group")
            .and_then(|relationship| relationship.attributes.as_ref())
            .and_then(|attributes| attributes.name.clone());
        if name.is_none() {
            name = self
                .relationships
                .iter()
                .find(|relationship| relationship.kind == "user")
                .and_then(|relationship| relationship.attributes.as_ref())
                .and_then(|attributes| attributes.username.clone());
        }
        if name.as_ref().is_none_or(|name| name.trim().is_empty()) {
            name.clone_from(&self.attributes.uploader_name);
        }
        name
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterAttributes {
    pub chapter: Option<String>,
    pub title: Option<String>,
    #[serde(rename = "publishAt")]
    pub publish_at: Option<String>,
    #[serde(rename = "uploaderName")]
    pub uploader_name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct AtHomeResponse {
    #[serde(rename = "baseUrl")]
    pub base_url: Option<String>,
    pub chapter: AtHomeChapter,
}

#[derive(Deserialize)]
pub(crate) struct AtHomeChapter {
    pub hash: String,
    pub data: Vec<String>,
}
