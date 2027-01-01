use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const UNKNOWN: i32 = 0;

const fn default_page() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct MangaPaginatedResponse {
    #[serde(default)]
    pub data: Vec<MangaDto>,
    #[serde(rename = "totalPages", default = "default_page")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: i32,
    title: String,
    slug: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "cover_image", default)]
    cover_image: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    views: Option<i32>,
    #[serde(default)]
    rating: Option<f32>,
    #[serde(rename = "updated_at", default)]
    pub updated_at: Option<String>,
}

impl MangaDto {
    pub(crate) fn views(&self) -> i32 {
        self.views.unwrap_or(0)
    }

    pub(crate) fn rating(&self) -> f32 {
        self.rating.unwrap_or(0.0)
    }

    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    pub(crate) fn is_novel(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|kind| kind.to_lowercase().contains("novel"))
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            url: format!("{}|{}", self.id, self.slug),
            thumbnail_url: self.cover_image.clone(),
            description: self.description.clone(),
            author: blank_to_none(self.author.clone()),
            artist: blank_to_none(self.artist.clone()),
            genre: self.kind.as_deref().map(titlecase_first),
            status: status_code(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

fn blank_to_none(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn titlecase_first(value: &str) -> String {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::new();
    if first.is_lowercase() {
        out.extend(first.to_uppercase());
    } else {
        out.push(first);
    }
    out.push_str(chars.as_str());
    out
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => ONGOING,
        Some("completed") => COMPLETED,
        Some("hiatus") => ON_HIATUS,
        _ => UNKNOWN,
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterPaginatedResponse {
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
    #[serde(rename = "totalPages", default = "default_page")]
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i32,
    #[serde(default)]
    pub number: Option<f32>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(rename = "created_at", default)]
    pub created_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        let mut name = String::new();
        if let Some(number) = self.number {
            name.push_str("Capítulo ");
            name.push_str(&number_label(number));
        }
        if let Some(title) = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty() && *title != "null")
        {
            if !name.is_empty() {
                name.push_str(" - ");
            }
            name.push_str(title);
        }
        if name.is_empty() {
            name.push_str("Capítulo");
        }
        SChapter {
            url: self.id.to_string(),
            name,
            date_upload: instant_ms(self.created_at.as_deref()),
            ..SChapter::default()
        }
    }
}

fn number_label(number: f32) -> String {
    let text = number.to_string();
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

pub(crate) fn instant_ms(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |moment| moment.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "image_url")]
    pub image_url: String,
}
