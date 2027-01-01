use ext_common::api::{SChapter, SManga, SourceError};

use crate::date::parse_local_date_time;
use crate::markdown::MarkdownDescription;

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const CANCELLED: i32 = 5;
const PLACEHOLDER_CREATOR: &str = "Updating";

#[derive(serde::Deserialize)]
pub(crate) struct ResponseDto<T> {
    pub data: T,
}

#[derive(serde::Deserialize)]
pub(crate) struct ListResponseDto {
    pub data: Vec<ComicDto>,
    pub meta: MetaDto,
}

#[derive(serde::Deserialize)]
pub(crate) struct MetaDto {
    pub page: i32,
    #[serde(rename = "total_pages")]
    pub total_pages: i32,
}

#[derive(serde::Deserialize)]
pub(crate) struct ComicDto {
    id: String,
    title: String,
    #[serde(default, rename = "cover_image")]
    cover_image: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    comic_type: Option<String>,
    #[serde(default)]
    genres: Option<Vec<GenreNameDto>>,
}

impl ComicDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone(),
            genre: genre_of(self.comic_type.as_deref(), self.genres.as_deref()),
            status: parse_status(self.status.as_deref()),
            ..SManga::default()
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ComicDetailDto {
    id: String,
    title: String,
    #[serde(default, rename = "alternative_titles")]
    alternative_titles: Option<String>,
    #[serde(default, rename = "cover_image")]
    cover_image: Option<String>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default, rename = "release_year")]
    release_year: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    comic_type: Option<String>,
    #[serde(default)]
    rating: Option<f64>,
    #[serde(default, rename = "rating_count")]
    rating_count: Option<i32>,
    #[serde(default)]
    genres: Option<Vec<GenreNameDto>>,
    pub chapters: Vec<ChapterDto>,
    #[serde(default, rename = "raw_chapters")]
    pub raw_chapters: Vec<ChapterDto>,
}

impl ComicDetailDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = MarkdownDescription::default();
        let rating = self.rating.filter(|_| self.rating_count.unwrap_or(0) > 0);
        description.rating(rating, 10.0, self.rating_count);
        description.info(&[self.release_year.as_deref()]);
        description.description(self.synopsis.as_deref());
        let alt_titles = self
            .alternative_titles
            .as_deref()
            .map_or_else(Vec::new, |titles| {
                titles
                    .split(" | ")
                    .map(str::to_owned)
                    .filter(|title| !title.eq_ignore_ascii_case(&self.title))
                    .collect()
            });
        description.alt_titles(&dedupe_ignore_case(&alt_titles), "Alternative Names");
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_image.clone(),
            author: creator(self.author.as_deref()),
            artist: creator(self.artist.as_deref()),
            genre: genre_of(self.comic_type.as_deref(), self.genres.as_deref()),
            status: parse_status(self.status.as_deref()),
            original_language: self
                .comic_type
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self
                .alternative_titles
                .iter()
                .flat_map(|s| s.split(" | "))
                .map(str::to_owned)
                .collect(),
            rating: rating
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 10.0, self.rating_count)),
            description: description.build(),
            ..SManga::default()
        }
    }
}

fn creator(value: Option<&str>) -> Option<String> {
    value
        .filter(|name| *name != PLACEHOLDER_CREATOR)
        .map(str::to_owned)
}

fn dedupe_ignore_case(titles: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    titles
        .iter()
        .filter(|title| seen.insert(title.to_lowercase()))
        .cloned()
        .collect()
}

#[derive(serde::Deserialize)]
pub(crate) struct GenreNameDto {
    name: String,
}

fn genre_of(comic_type: Option<&str>, genres: Option<&[GenreNameDto]>) -> Option<String> {
    let mut list: Vec<&str> = Vec::new();
    if let Some(comic_type) = comic_type {
        list.push(comic_type);
    }
    if let Some(genres) = genres {
        list.extend(genres.iter().map(|genre| genre.name.as_str()));
    }
    let mut seen = std::collections::HashSet::new();
    list.retain(|name| seen.insert(*name));
    let joined = list.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing" | "on-going") => ONGOING,
        Some("completed") => COMPLETED,
        Some("hiatus") => ON_HIATUS,
        Some("cancelled") => CANCELLED,
        _ => 0,
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    chapter_number: f32,
    #[serde(default, rename = "created_at")]
    created_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, raw: bool) -> SChapter {
        let number = format_chapter_number(self.chapter_number);
        SChapter {
            url: self.id.clone(),
            name: format!("Chapter {number}"),
            number: Some(self.chapter_number.to_string()),
            chapter_number: self.chapter_number,
            scanlator: if raw { Some("Raw".to_owned()) } else { None },
            date_upload: self.created_at.as_deref().map_or(0, parse_local_date_time),
            ..SChapter::default()
        }
    }
}

fn format_chapter_number(number: f32) -> String {
    let text = number.to_string();
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

#[derive(serde::Deserialize)]
pub(crate) struct ReaderDto {
    pub pages: Vec<PageDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "image_url")]
    pub image_url: String,
    #[serde(default, rename = "backup_url")]
    pub backup_url: Option<String>,
    #[serde(rename = "page_order")]
    pub page_order: i32,
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_chapter_numbers_without_a_trailing_zero() {
        assert_eq!(format_chapter_number(130.0), "130");
        assert_eq!(format_chapter_number(98.5), "98.5");
        assert_eq!(format_chapter_number(-1.0), "-1");
    }

    #[test]
    fn maps_status_labels() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(Some("Hiatus")), 6);
        assert_eq!(parse_status(Some("Cancelled")), 5);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn joins_the_type_and_genres_without_repeats() {
        let json = r#"{"id":"x","title":"t","type":"Manhwa","genres":[{"name":"Manhwa"},{"name":"Romance"}]}"#;
        let comic: ComicDto = parse(json).unwrap();
        assert_eq!(comic.to_smanga().genre.as_deref(), Some("Manhwa, Romance"));
    }
}
