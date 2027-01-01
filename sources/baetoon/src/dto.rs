use ext_common::api::SChapter;
use serde::Deserialize;

use crate::markdown::MarkdownDescription;

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    pub data: Vec<TitleDto>,
    pub pagination: PaginationDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaginationDto {
    pub page: i32,
    pub total_pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TitleDto {
    pub id: String,
    pub title: String,
    cover_normal: Option<String>,
    author: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    status: Option<String>,
}

impl TitleDto {
    pub(crate) fn to_s_manga(&self) -> ext_common::api::SManga {
        ext_common::api::SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_normal.clone(),
            author: self.author.clone().filter(|name| !is_placeholder(name)),
            genre: non_empty(self.tags.join(", ")),
            status: parse_status(self.status.as_deref()),
            ..ext_common::api::SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailDto {
    pub id: String,
    title: String,
    #[serde(default)]
    alternative_names: Vec<String>,
    cover_normal: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    released: Option<String>,
    #[serde(default)]
    official_translation: bool,
    #[serde(default)]
    anime_adaptation: bool,
    description: Option<String>,
    pub chapters: Vec<ChapterDto>,
}

impl DetailDto {
    pub(crate) fn to_s_manga(&self) -> ext_common::api::SManga {
        let mut genre_parts: Vec<String> = Vec::new();
        genre_parts.extend(self.kind.clone());
        genre_parts.extend(self.tags.iter().cloned());
        genre_parts.extend(self.keywords.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        let genre = genre_parts
            .into_iter()
            .filter(|part| seen.insert(part.clone()))
            .collect::<Vec<_>>()
            .join(", ");

        let mut description = MarkdownDescription::default();
        let year = self
            .released
            .as_deref()
            .filter(|released| is_year(released));
        description.info(&[
            year,
            self.official_translation.then_some("Official translation"),
            self.anime_adaptation.then_some("Anime adaptation"),
        ]);
        description.description(self.description.as_deref());
        description.alt_titles(&self.alternative_names, &self.title);

        ext_common::api::SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_normal.clone(),
            author: self.author.clone().filter(|name| !is_placeholder(name)),
            artist: self.artist.clone().filter(|name| !is_placeholder(name)),
            genre: non_empty(genre),
            status: parse_status(self.status.as_deref()),
            alt_titles: self
                .alternative_names
                .iter()
                .filter(|t| *t != &self.title)
                .cloned()
                .collect(),
            description: description.build(),
            initialized: true,
            ..ext_common::api::SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub number: String,
    pub title: String,
    pub sources: Vec<UploadDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UploadDto {
    pub id: String,
    datetime: Option<String>,
    pub source_name: String,
}

impl UploadDto {
    pub(crate) fn to_s_chapter(&self, chapter: &ChapterDto, label: &str) -> SChapter {
        let mut result = SChapter {
            number: chapter
                .number
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(ext_common::metadata::chapter_number_string),
            url: self.id.clone(),
            name: chapter.title.clone(),
            scanlator: Some(label.to_owned()),
            date_upload: parse_instant(self.datetime.as_deref()),
            ..SChapter::default()
        };
        if let Ok(number) = chapter.number.parse::<f32>() {
            result.chapter_number = number;
        }
        result
    }
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub pages: Vec<String>,
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn is_placeholder(name: &str) -> bool {
    name == "Korean Creator" || name == "Korean Studio"
}

fn is_year(value: &str) -> bool {
    value.len() == 4 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    }
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn chapter_uploads<'a>(
    chapter: &'a ChapterDto,
    blocked: &[String],
) -> Vec<&'a UploadDto> {
    chapter
        .sources
        .iter()
        .filter(|upload| !blocked.contains(&upload.source_name.to_lowercase()))
        .collect()
}

pub(crate) fn to_s_chapters(
    chapter: &ChapterDto,
    mode: &str,
    preferred: &[String],
    blocked: &[String],
) -> Vec<SChapter> {
    let uploads = chapter_uploads(chapter, blocked);
    match mode {
        "all" => uploads
            .iter()
            .enumerate()
            .map(|(index, upload)| {
                let copy = uploads
                    .get(..=index)
                    .unwrap_or_default()
                    .iter()
                    .filter(|other| other.source_name == upload.source_name)
                    .count();
                let label = if copy > 1 {
                    format!("{} ({copy})", upload.source_name)
                } else {
                    upload.source_name.clone()
                };
                upload.to_s_chapter(chapter, &label)
            })
            .collect(),
        "chapter" => {
            let chosen = preferred
                .iter()
                .find_map(|group| {
                    uploads
                        .iter()
                        .find(|upload| upload.source_name.to_lowercase() == *group)
                })
                .or_else(|| uploads.first());
            chosen.map_or_else(Vec::new, |upload| {
                vec![upload.to_s_chapter(chapter, &upload.source_name)]
            })
        }
        _ => {
            let mut seen = std::collections::HashSet::new();
            uploads
                .into_iter()
                .filter(|upload| seen.insert(upload.source_name.clone()))
                .map(|upload| upload.to_s_chapter(chapter, &upload.source_name))
                .collect()
        }
    }
}
