use std::collections::HashMap;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub struct BrowseDto {
    pub result: Option<BrowseResultDto>,
}

#[derive(Deserialize)]
pub struct BrowseResultDto {
    pub items: Vec<MangaDto>,
    page: i32,
    pages: i32,
}

impl BrowseResultDto {
    pub fn has_next_page(&self) -> bool {
        self.page + 1 < self.pages
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaDto {
    id: String,
    title: String,
    #[serde(default)]
    pub alt_title: Option<String>,
    #[serde(default)]
    pub native: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    demographic: Option<String>,
    #[serde(default)]
    tag_names: Vec<String>,
    #[serde(default)]
    editions: Option<Value>,
}

impl MangaDto {
    pub fn genres(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.tag_names.len() + 1);
        if let Some(demo) = self.demographic.as_deref() {
            out.push(capitalize_first(demo));
        }
        out.extend(self.tag_names.iter().cloned());
        out
    }

    fn cover_file(&self, english: bool, editions: Option<&EditionsDto>) -> Option<String> {
        let english_edition = editions
            .and_then(|ed| ed.e.as_deref())
            .map(|id| format!("ed-e-{id}.webp"));
        let original_edition = editions
            .and_then(|ed| ed.o.as_deref())
            .map(|id| format!("ed-o-{id}.webp"));
        let preferred = if english {
            english_edition.or(original_edition)
        } else {
            original_edition.or(english_edition)
        };
        preferred.or_else(|| self.cover.clone())
    }

    pub fn to_smanga(
        &self,
        base_url: &str,
        english_covers: bool,
        editions_override: Option<&EditionsDto>,
    ) -> SManga {
        let inline_editions: Option<EditionsDto> = self
            .editions
            .as_ref()
            .filter(|value| value.is_object())
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let editions = editions_override.or(inline_editions.as_ref());
        let thumbnail_url = self
            .cover_file(english_covers, editions)
            .map(|file| format!("{base_url}/api/cover/{}/{file}", self.id));
        let genres = self.genres();
        let status = match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("cancelled") => 5,
            Some("hiatus") => 6,
            _ => 0,
        };
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            author: (!self.authors.is_empty()).then(|| self.authors.join(", ")),
            artist: (!self.artists.is_empty()).then(|| self.artists.join(", ")),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status,
            ..SManga::default()
        }
    }
}

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

#[derive(Deserialize)]
pub struct EditionsDto {
    #[serde(default)]
    pub e: Option<String>,
    #[serde(default)]
    pub o: Option<String>,
}

#[derive(Deserialize)]
pub struct CoverDto {
    #[serde(default)]
    pub editions: Option<EditionsDto>,
}

#[derive(Deserialize)]
pub struct MangaPageDto {
    pub manga: MangaDto,
}

#[derive(Deserialize)]
pub struct DescriptionDto {
    pub text: String,
}

#[derive(Deserialize)]
pub struct TagListDto {
    pub tags: Vec<TagDto>,
}

#[derive(Deserialize)]
pub struct TagDto {
    pub name: String,
    pub spoiler: bool,
}

#[derive(Deserialize)]
pub struct LdScriptDto {
    #[serde(rename = "dangerouslySetInnerHTML")]
    pub content: LdContentDto,
}

#[derive(Deserialize)]
pub struct LdContentDto {
    #[serde(rename = "__html")]
    pub json: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LdJsonDto {
    #[serde(default)]
    pub alternate_name: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChaptersDto {
    pub chapters: Vec<ChapterDto>,
    #[serde(default)]
    pub numbers_reset: bool,
}

#[derive(Deserialize)]
pub struct ChapterLikesDto {
    #[serde(default)]
    pub likes: HashMap<String, i32>,
}

#[derive(Deserialize)]
pub struct ChapterDto {
    pub id: String,
    #[serde(default)]
    volume: Option<Value>,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    title: Option<String>,
    pages: i32,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
    #[serde(default)]
    also: Vec<String>,
}

impl ChapterDto {
    fn volume_str(&self) -> Option<String> {
        match self.volume.as_ref()? {
            Value::String(text) => Some(text.clone()),
            Value::Number(num) => Some(num.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            _ => None,
        }
    }

    pub fn key(&self, numbers_reset: bool) -> String {
        if numbers_reset {
            format!(
                "{}|{}",
                self.volume_str().unwrap_or_default(),
                self.number.as_deref().unwrap_or_default()
            )
        } else if let Some(number) = self.number.as_deref() {
            number.to_owned()
        } else {
            format!("one:{}", self.title.as_deref().unwrap_or(&self.id))
        }
    }

    pub fn is_from_group(&self, name: &str) -> bool {
        let needle = name.to_lowercase();
        self.groups
            .iter()
            .any(|group| group.to_lowercase().contains(&needle))
    }

    fn name(&self) -> String {
        match self.number.as_deref() {
            None => self.title.clone().unwrap_or_else(|| "Oneshot".to_owned()),
            Some(number) => {
                let prefix = match self.volume_str() {
                    Some(volume) => format!("Vol. {volume} Ch. {number}"),
                    None => format!("Ch. {number}"),
                };
                match self.title.as_deref() {
                    Some(title) => format!("{prefix}: {title}"),
                    None => prefix,
                }
            }
        }
    }

    fn chapter_number(&self) -> f32 {
        self.number
            .as_deref()
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(-1.0)
    }

    fn date_upload(&self) -> i64 {
        self.date
            .as_deref()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis())
    }

    pub fn to_schapter(&self) -> SChapter {
        let mut memo = Map::new();
        memo.insert("pages".to_owned(), Value::from(self.pages));
        SChapter {
            url: self.id.clone(),
            name: self.name(),
            chapter_number: self.chapter_number(),
            scanlator: (!self.groups.is_empty()).then(|| self.groups.join(" · ")),
            date_upload: self.date_upload(),
            memo,
        }
    }

    pub fn other_uploads(&self) -> Vec<SChapter> {
        let name = self.name();
        let chapter_number = self.chapter_number();
        self.also
            .iter()
            .map(|id| SChapter {
                url: id.clone(),
                name: name.clone(),
                chapter_number,
                scanlator: Some("Another upload".to_owned()),
                date_upload: 0,
                memo: Map::new(),
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub struct ReaderChapterDto {
    pub pages: i32,
}

#[derive(Deserialize)]
pub struct TagsDto {
    pub tags: Vec<FilterTagDto>,
}

#[derive(Clone, Deserialize)]
pub struct FilterTagDto {
    pub id: String,
    pub name: String,
    pub group: String,
}
