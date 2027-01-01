use std::collections::HashMap;

use chrono::{DateTime, Local, NaiveDate, TimeZone};
use ext_common::api::{ContentRating, MangaStats, SChapter, SManga};
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;
use serde_json::{Map, Value};

const MAX_PAGES: i32 = 250;

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    pub items: Vec<MangaDto>,
    #[serde(default)]
    page: i32,
    #[serde(default)]
    pub pages: i32,
}

impl MangaListDto {
    pub(crate) fn has_next_page(&self) -> bool {
        self.page + 1 < self.pages.min(MAX_PAGES)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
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
    original_language: Option<String>,
    #[serde(default)]
    demographic: Option<String>,
    #[serde(default)]
    follows: Option<i64>,
    #[serde(default)]
    suggestive: bool,
    #[serde(default)]
    adult: bool,
    #[serde(default, rename = "porn")]
    pornographic: bool,
    #[serde(default)]
    tag_names: Vec<String>,
    #[serde(default)]
    editions: Option<EditionsDto>,
}

impl MangaDto {
    pub(crate) fn genres(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.tag_names.len() + 1);
        if let Some(demo) = self.demographic.as_deref() {
            out.push(capitalize_first(demo));
        }
        out.extend(self.tag_names.iter().cloned());
        out
    }

    fn cover_file(&self, english: bool) -> Option<String> {
        let english_edition = self
            .editions
            .as_ref()
            .and_then(|ed| ed.e.as_deref())
            .map(|id| format!("ed-e-{id}.webp"));
        let original_edition = self
            .editions
            .as_ref()
            .and_then(|ed| ed.o.as_deref())
            .map(|id| format!("ed-o-{id}.webp"));
        let preferred = if english {
            english_edition.or(original_edition)
        } else {
            original_edition.or(english_edition)
        };
        preferred.or_else(|| self.cover.clone())
    }

    pub(crate) fn to_smanga(&self, image_url: &str, english_covers: bool) -> SManga {
        let thumbnail_url = self
            .cover_file(english_covers)
            .map(|file| format!("{image_url}/api/cover/{}/{file}", self.id));
        let genres = self.genres();
        let status = match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("hiatus") => 6,
            Some("cancelled") => 5,
            _ => 0,
        };
        let content_rating = if self.pornographic {
            ContentRating::Adults
        } else if self.adult {
            ContentRating::Mature
        } else if self.suggestive {
            ContentRating::Teen
        } else {
            ContentRating::Everyone
        };
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url,
            author: (!self.authors.is_empty()).then(|| self.authors.join(", ")),
            artist: (!self.artists.is_empty()).then(|| self.artists.join(", ")),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            original_language: self
                .original_language
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
            content_rating: Some(content_rating),
            stats: MangaStats {
                followers: self.follows,
                ..MangaStats::default()
            },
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
pub(crate) struct EditionsDto {
    #[serde(default)]
    pub e: Option<String>,
    #[serde(default)]
    pub o: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DescriptionDto {
    pub text: String,
}

#[derive(Deserialize)]
pub(crate) struct TagListDto {
    pub tags: Vec<TagDto>,
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    pub name: String,
    pub spoiler: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LdJsonDto {
    #[serde(default)]
    pub alternate_name: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChaptersDto {
    pub chapters: Vec<ChapterDto>,
    #[serde(default)]
    pub numbers_reset: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterLikesDto {
    #[serde(default)]
    pub likes: HashMap<String, i32>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: String,
    #[serde(default)]
    volume: Option<Value>,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    title: Option<String>,
    pub pages: i32,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
    #[serde(default)]
    pub alt: bool,
}

impl ChapterDto {
    fn volume_str(&self) -> Option<String> {
        match self.volume.as_ref()? {
            Value::String(text) => Some(text.clone()),
            Value::Number(num) => Some(num.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            Value::Null | Value::Array(_) | Value::Object(_) => None,
        }
    }

    pub(crate) fn key(&self, numbers_reset: bool) -> String {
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

    pub(crate) fn is_from_group(&self, name: &str) -> bool {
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
        let Some(raw) = self.date.as_deref() else {
            return 0;
        };
        if raw.len() == 10 {
            return NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .and_then(|dt| Local.from_local_datetime(&dt).earliest())
                .map_or(0, |dt| dt.timestamp_millis());
        }
        DateTime::parse_from_rfc3339(raw).map_or(0, |dt| dt.timestamp_millis())
    }

    pub(crate) fn to_schapter(&self) -> SChapter {
        let mut memo = Map::new();
        memo.insert("pages".to_owned(), Value::from(self.pages));
        let volume = self
            .volume_str()
            .and_then(|v| v.parse::<i32>().ok())
            .map(|v| v.to_string());
        let number = self
            .number
            .as_deref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .map(chapter_number_string);
        SChapter {
            url: self.id.clone(),
            name: self.name(),
            chapter_number: self.chapter_number(),
            volume,
            number,
            scanlator: (!self.groups.is_empty()).then(|| self.groups.join(" · ")),
            scanlators: self.groups.clone(),
            date_upload: self.date_upload(),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct TagsDto {
    pub tags: Vec<FilterTagDto>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct FilterTagDto {
    pub id: String,
    pub name: String,
    pub group: String,
}
