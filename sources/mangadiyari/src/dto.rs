use ext_common::api::{SChapter, SManga, SourceError};
use serde_json::{Map, Value};

use crate::date::parse_instant;
use crate::html::{paragraph_gap, resolve_image, uppercase_first, whole_text};

const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const CANCELLED: i32 = 5;

#[derive(serde::Deserialize)]
pub(crate) struct SeriesListResponse {
    pub series: Vec<SeriesDto>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

#[derive(serde::Deserialize)]
pub(crate) struct LatestUpdatesResponse {
    pub updates: Vec<SeriesDto>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

#[derive(serde::Deserialize)]
pub(crate) struct SeriesDetailsResponse {
    pub series: SeriesDto,
    pub chapters: Vec<ChapterDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct SeriesDto {
    pub slug: String,
    title: String,
    #[serde(default, rename = "cover_url")]
    cover_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    series_type: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default, rename = "alt_names")]
    alt_names: Option<String>,
}

impl SeriesDto {
    pub(crate) fn to_smanga(&self, base_url: &str) -> SManga {
        let mut genre: Vec<String> = Vec::new();
        if let Some(series_type) = &self.series_type {
            genre.push(uppercase_first(series_type));
        }
        genre.extend(self.genres.iter().cloned());
        let genres = genre;
        let genre = genres.join(", ");
        let mut description = String::new();
        if let Some(raw) = &self.description {
            description.push_str(&paragraph_gap(&whole_text(raw)));
        }
        if let Some(alt_names) = self
            .alt_names
            .as_deref()
            .filter(|names| !names.trim().is_empty())
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("Alternatif isimler: ");
            description.push_str(alt_names);
        }
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .cover_url
                .as_deref()
                .map(|url| resolve_image(base_url, url)),
            author: self.author.clone(),
            artist: self.artist.clone(),
            genres,
            original_language: self
                .series_type
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles: self.alt_names.iter().cloned().collect(),
            genre: if genre.is_empty() { None } else { Some(genre) },
            status: match self.status.as_deref() {
                Some("ongoing") => ONGOING,
                Some("completed") => COMPLETED,
                Some("hiatus") => ON_HIATUS,
                Some("cancelled") => CANCELLED,
                _ => 0,
            },
            description: if description.trim().is_empty() {
                None
            } else {
                Some(description)
            },
            ..SManga::default()
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ChapterDto {
    id: i32,
    #[serde(rename = "chapter_number")]
    pub chapter_number: f64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "publish_at")]
    publish_at: Option<String>,
    #[serde(default, rename = "created_at")]
    created_at: Option<String>,
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, slug: &str) -> SChapter {
        let number = self.chapter_number.to_string();
        let number = number.strip_suffix(".0").unwrap_or(&number);
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::from(slug));
        memo.insert("number".to_owned(), Value::from(number));
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(|| format!("Bölüm {number}"), str::to_owned);
        let date = self.publish_at.as_deref().or(self.created_at.as_deref());
        SChapter {
            url: self.id.to_string(),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.chapter_number,
            )),
            chapter_number: self.chapter_number.to_string().parse().unwrap_or(-1.0),
            date_upload: date.map_or(0, parse_instant),
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ChapterPagesResponse {
    pub pages: Vec<PageDto>,
}

#[derive(serde::Deserialize)]
pub(crate) struct PageDto {
    #[serde(rename = "page_number")]
    pub page_number: i32,
    #[serde(rename = "display_image")]
    pub display_image: String,
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, SourceError> {
    serde_json::from_str(text).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(json: &str) -> SeriesDto {
        parse(json).unwrap()
    }

    #[test]
    fn resolves_covers_and_types_the_genre_list() {
        let manga = series(
            r#"{"slug":"s","title":"T","cover_url":"/c.jpg","type":"manhua","genres":["Aksiyon"]}"#,
        )
        .to_smanga("https://mangadiyari.com");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://mangadiyari.com/c.jpg")
        );
        assert_eq!(manga.genre.as_deref(), Some("Manhua, Aksiyon"));
        assert_eq!(manga.status, 0);
        assert_eq!(manga.description, None);
    }

    #[test]
    fn maps_chapter_numbers_into_the_memo() {
        let chapter: ChapterDto =
            parse(r#"{"id":899,"chapter_number":793.0,"title":"","created_at":null}"#).unwrap();
        let chapter = chapter.to_schapter("ben-olumsuzum");
        assert_eq!(chapter.url, "899");
        assert_eq!(chapter.name, "Bölüm 793");
        assert_eq!(
            chapter.memo.get("slug"),
            Some(&Value::from("ben-olumsuzum"))
        );
        assert_eq!(chapter.memo.get("number"), Some(&Value::from("793")));
        assert_eq!(chapter.date_upload, 0);
    }
}
