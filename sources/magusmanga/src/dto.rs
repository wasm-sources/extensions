use chrono::DateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct SeriesPageDto {
    pub data: Vec<SeriesDto>,
    pub next: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub cover: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDetailsDto {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub alternative_titles: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub cover: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    pub release_date: Option<String>,
    pub genres: Vec<GenreDto>,
    pub stats: StatsDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatsDto {
    pub average_rating: Option<f32>,
    pub review_count: i64,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterPageDto {
    pub data: Vec<ChapterDto>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: i64,
    pub slug: String,
    pub number: f64,
    pub title: Option<String>,
    pub created_at: String,
    pub requires_purchase: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterImagesDto {
    pub images: Vec<ImageDto>,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    pub url: String,
    pub order: i32,
}

impl SeriesDto {
    pub(crate) fn is_novel(&self) -> bool {
        self.kind == "NOVEL"
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("{}#{}", self.slug, self.id),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: status_code(&self.status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl SeriesDetailsDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut genres = vec![capitalize(&self.kind.to_lowercase())];
        for genre in &self.genres {
            if !genres.contains(&genre.name) {
                genres.push(genre.name.clone());
            }
        }
        SManga {
            url: format!("{}#{}", self.slug, self.id),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            author: self.author.clone(),
            artist: self.artist.clone(),
            description: self.build_description(),
            original_language: ext_common::metadata::comic_type_language(&self.kind)
                .map(str::to_owned),
            alt_titles: self
                .alternative_titles
                .as_deref()
                .into_iter()
                .flat_map(|v| v.lines().map(str::to_owned))
                .collect(),
            rating: self.stats.average_rating.and_then(|v| {
                ext_common::metadata::rating_from_scale(
                    f64::from(v),
                    5.,
                    self.stats.review_count.try_into().ok(),
                )
            }),
            extra_info: [("Released", self.release_date.clone())]
                .into_iter()
                .filter_map(|(label, value)| {
                    Some(ext_common::api::ExtraInfo {
                        label: label.into(),
                        value: value.filter(|v| !v.trim().is_empty())?,
                    })
                })
                .collect(),
            genre: None,
            genres,
            status: status_code(&self.status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn build_description(&self) -> Option<String> {
        let mut markdown = MarkdownDescription::default();
        if let Some(html) = self.description.as_deref() {
            markdown.description_html(html, "https://magustoon.org", false);
        }
        markdown.build()
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, series_slug: &str) -> SChapter {
        let number = self.number.to_string();

        let suffix = self
            .title
            .as_deref()
            .filter(|title| !title.is_empty())
            .map_or_else(String::new, |title| format!(" - {title}"));
        SChapter {
            url: format!("/series/{series_slug}/{}#{}", self.slug, self.id),
            name: format!("Chapter {number}{suffix}"),
            number: Some(self.number.to_string()),
            content_access: if self.requires_purchase {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter_number field requires f32 alongside the full precision number"
            )]
            chapter_number: self.number as f32,
            scanlator: None,
            date_upload: DateTime::parse_from_rfc3339(&self.created_at)
                .map_or(0, |date| date.timestamp_millis()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn status_code(status: &str) -> i32 {
    match status {
        "ONGOING" | "MASS_RELEASED" => STATUS_ONGOING,
        "COMING_SOON" => 8,
        "COMPLETED" => STATUS_COMPLETED,
        "HIATUS" => STATUS_ON_HIATUS,
        "CANCELLED" => STATUS_CANCELLED,
        "DROPPED" => 7,
        _ => STATUS_UNKNOWN,
    }
}
