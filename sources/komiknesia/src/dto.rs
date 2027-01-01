use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use regex::Regex;
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

static PARAGRAPH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"</?p\s*/?>").ok());

#[derive(Deserialize)]
pub(crate) struct EncryptedEnvelopeDto {
    pub data: String,
    pub time: f64,
}

#[derive(Deserialize)]
pub(crate) struct PayloadDto<T> {
    pub data: T,
    pub meta: Option<MetaDto>,
}

#[derive(Deserialize)]
pub(crate) struct MetaDto {
    pub page: i32,
    pub total_pages: i32,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub title: String,
    pub slug: String,
    pub alternative_name: Option<String>,
    pub author: Option<String>,
    pub sinopsis: Option<String>,
    pub cover: Option<String>,
    pub status: Option<String>,
    pub genres: Option<Vec<GenreDto>>,
    pub chapters: Option<Vec<ChapterDto>>,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let genres: Vec<&str> = self
            .genres
            .iter()
            .flatten()
            .map(|genre| genre.name.as_str())
            .collect();
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            author: self.author.clone(),
            artist: None,
            description: self.sinopsis.as_ref().map(|s| {
                PARAGRAPH_RE
                    .as_ref()
                    .map_or_else(|| s.clone(), |r| r.replace_all(s, "").into_owned())
            }),
            genres: genres.iter().map(|s| (*s).to_owned()).collect(),
            alt_titles: self
                .alternative_name
                .iter()
                .flat_map(|s| s.split(','))
                .map(str::to_owned)
                .collect(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: status_code(self.status.as_deref()),
            thumbnail_url: self.cover.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub number: String,
    pub title: String,
    pub slug: String,
    pub created_at: Option<DateDto>,
    pub scheduled_release_at: Option<DateDto>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        let seconds = self
            .scheduled_release_at
            .as_ref()
            .or(self.created_at.as_ref())
            .map_or(0, |date| date.time);
        SChapter {
            url: self.slug.clone(),
            name: self.title.clone(),
            number: Some(ext_common::metadata::chapter_number_string(
                self.number.parse().ok().unwrap_or(f64::NAN),
            )),
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            scanlator: None,
            date_upload: seconds.wrapping_mul(1000),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DateDto {
    pub time: i64,
}

#[derive(Deserialize)]
pub(crate) struct PageListDto {
    pub images: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_time_prefers_the_scheduled_date() {
        let chapter: ChapterDto = serde_json::from_str(
            r#"{"number":"3.5","title":"T","slug":"s","created_at":{"time":10},"scheduled_release_at":{"time":20}}"#,
        )
        .expect("valid chapter json");
        let converted = chapter.to_schapter();
        assert_eq!(converted.date_upload, 20_000);
        assert!((converted.chapter_number - 3.5).abs() < f32::EPSILON);
    }

    #[test]
    fn status_words_map_to_codes() {
        assert_eq!(status_code(Some("HIATUS")), STATUS_ON_HIATUS);
        assert_eq!(status_code(Some("Completed")), STATUS_COMPLETED);
        assert_eq!(status_code(None), STATUS_UNKNOWN);
    }
}
