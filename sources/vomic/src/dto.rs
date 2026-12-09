use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

use crate::date::{group_digits, parse_date_time};

#[derive(Deserialize)]
pub struct Envelope<T> {
    data: Option<T>,
    code: Option<i32>,
    message: Option<String>,
}

impl<T> Envelope<T> {
    pub fn result(self) -> Result<T, SourceError> {
        if self.code != Some(200) {
            let message = self
                .message
                .unwrap_or_else(|| format!("Request Failed ({})", self.code.unwrap_or_default()));
            return Err(SourceError::Other(message));
        }
        self.data
            .ok_or_else(|| SourceError::Other("missing data".to_owned()))
    }
}

#[derive(Deserialize)]
pub struct Token {
    pub token: String,
}

#[derive(serde::Serialize)]
pub struct LoginPayload<'a> {
    pub identity: &'a str,
    pub password: &'a str,
}

#[derive(Deserialize)]
pub struct Manga {
    id: i32,
    name: String,
    intro: Option<String>,
    cover: Option<String>,
    author: Option<String>,
    process: Option<String>,
    tags: Option<String>,
    #[serde(default)]
    cat: Vec<Category>,
    #[serde(default)]
    tag: Vec<MangaTag>,
    #[serde(rename = "likes_num", default)]
    likes: i32,
    #[serde(rename = "view_num", default)]
    views: i32,
    #[serde(rename = "chapter_list", default)]
    chapter_list: Vec<ChapterGroup>,
}

impl Manga {
    #[must_use]
    pub fn to_smanga(&self) -> SManga {
        let mut genre: Vec<String> = self.cat.iter().map(|cat| cat.name.clone()).collect();
        genre.extend(self.tag.iter().map(|tag| tag.name.clone()));
        if let Some(tags) = &self.tags {
            genre.extend(
                tags.split(' ')
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_owned),
            );
        }
        let mut seen: Vec<String> = Vec::new();
        genre.retain(|name| {
            let fresh = !seen.contains(name);
            if fresh {
                seen.push(name.clone());
            }
            fresh
        });
        let mut description = format!(
            " 👁️ {} - ❤️ {}",
            group_digits(i64::from(self.views)),
            group_digits(i64::from(self.likes))
        );
        if let Some(intro) = self
            .intro
            .as_deref()
            .filter(|intro| !intro.trim().is_empty())
        {
            description.push_str("\n\n");
            description.push_str(intro);
        }
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.clone(),
            artist: None,
            author: self.author.clone(),
            description: Some(description),
            genre: Some(genre.join(", ")),
            status: match self.process.as_deref() {
                Some("连载中") => 1,
                Some("已完结") => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::default(),
        }
    }

    #[must_use]
    pub fn chapters(&self) -> Vec<SChapter> {
        self.chapter_list
            .iter()
            .flat_map(|group| group.values.iter())
            .map(Chapter::to_schapter)
            .collect()
    }
}

#[derive(Deserialize)]
pub struct Category {
    #[expect(dead_code, reason = "the original DTO parses it without using it")]
    pub id: i32,
    pub name: String,
}

#[derive(Deserialize)]
pub struct MangaTag {
    name: String,
}

#[derive(Deserialize)]
pub struct ChapterGroup {
    #[serde(default)]
    values: Vec<Chapter>,
}

#[derive(Deserialize)]
pub struct Chapter {
    id: i32,
    name: String,
    #[serde(rename = "car_id")]
    manga_id: i32,
    #[serde(rename = "group_name")]
    group_name: Option<String>,
    #[serde(rename = "updated_at")]
    updated_at: Option<String>,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

impl Chapter {
    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("{}/{}", self.manga_id, self.id),
            name: self.name.clone(),
            chapter_number: -1.0,
            scanlator: self.group_name.clone(),
            date_upload: parse_date_time(self.created_at.as_deref().or(self.updated_at.as_deref())),
            memo: Map::default(),
        }
    }
}

#[derive(Deserialize)]
pub struct Pages {
    #[serde(rename = "img_list", default)]
    pub images: Vec<Image>,
}

#[derive(Deserialize)]
pub struct Image {
    pub url: Option<String>,
}
