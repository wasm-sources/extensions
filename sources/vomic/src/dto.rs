use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::Map;

use crate::date::{group_digits, parse_date_time};

#[derive(Deserialize)]
pub(crate) struct Envelope<T> {
    data: Option<T>,
    code: Option<i32>,
    message: Option<String>,
}

impl<T> Envelope<T> {
    pub(crate) fn result(self) -> Result<T, SourceError> {
        if self.code != Some(200) {
            let message = self
                .message
                .unwrap_or_else(|| format!("请求失败 ({})", self.code.unwrap_or_default()));
            return Err(SourceError::Other(format!(
                "java.lang.Exception: {message}"
            )));
        }
        self.data
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))
    }
}

#[derive(Deserialize)]
pub(crate) struct LoginResult {
    token: Option<String>,
    code: Option<i32>,
    message: Option<String>,
}

impl LoginResult {
    pub(crate) fn result(self) -> Result<String, SourceError> {
        match self.token {
            Some(token) if self.code == Some(200) => Ok(token),
            _ => {
                let message = self
                    .message
                    .unwrap_or_else(|| format!("登录失败 ({})", self.code.unwrap_or_default()));
                Err(SourceError::Other(format!(
                    "java.lang.Exception: {message}"
                )))
            }
        }
    }
}

#[derive(serde::Serialize)]
pub(crate) struct LoginPayload<'a> {
    pub identity: &'a str,
    pub password: &'a str,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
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
    pub(crate) fn to_smanga(&self) -> SManga {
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
        let mut description = MarkdownDescription::default();
        description.info(&format!("👁️ {}", group_digits(i64::from(self.views))));
        description.info(&format!("❤️ {}", group_digits(i64::from(self.likes))));
        description.description_text(self.intro.as_deref().unwrap_or_default());
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.clone(),
            artist: None,
            author: self.author.clone(),
            stats: ext_common::api::MangaStats {
                views: Some(i64::from(self.views)),
                likes: Some(i64::from(self.likes)),
                followers: None,
            },
            description: description.build(),
            genre: (!genre.is_empty()).then(|| genre.join(", ")),
            genres: genre,
            status: match self.process.as_deref() {
                Some("连载中") => 1,
                Some("已完结") => 2,
                _ => 0,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::default(),
            ..Default::default()
        }
    }

    #[must_use]
    pub(crate) fn chapters(&self) -> Vec<SChapter> {
        self.chapter_list
            .iter()
            .flat_map(|group| group.values.iter())
            .map(Chapter::to_schapter)
            .collect()
    }
}

#[derive(Deserialize)]
pub(crate) struct Category {
    #[expect(dead_code, reason = "the original DTO parses it without using it")]
    pub id: i32,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct MangaTag {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterGroup {
    #[serde(default)]
    values: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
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
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Pages {
    #[serde(rename = "img_list", default)]
    pub images: Vec<Image>,
}

#[derive(Deserialize)]
pub(crate) struct Image {
    pub url: Option<String>,
}
