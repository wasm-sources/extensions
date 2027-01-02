use std::sync::LazyLock;

use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, json};

static NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?").ok());

#[derive(Deserialize)]
pub(crate) struct WrapperContent {
    pub hits: Vec<MangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaDto {
    pub id: i64,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
    #[serde(default)]
    pub artists: Option<Vec<String>>,
    #[serde(default)]
    pub r#type: Option<String>,
    #[serde(default)]
    pub content_rating: Option<String>,
}

impl MangaDto {
    pub(crate) fn into_smanga(self, manga_path: &str) -> SManga {
        let mut genre_parts = self.genres.unwrap_or_default();
        let original_language = self
            .r#type
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned);
        if let Some(kind) = self.r#type {
            genre_parts.push(kind);
        }
        if let Some(rating) = self.content_rating {
            genre_parts.push(rating);
        }
        let status = match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("ongoing") => 1,
            Some("completed") => 2,
            Some("cancelled") => 5,
            Some("hiatus") => 6,
            _ => 0,
        };
        let mut memo = Map::new();
        memo.insert("mangaId".to_owned(), json!(self.id));
        SManga {
            url: format!("/{manga_path}/{}", self.slug),
            title: Some(self.title),
            thumbnail_url: self.cover_url,
            artist: self.artists.map(|list| list.join(", ")),
            author: self.authors.map(|list| list.join(", ")),
            description: self.synopsis,
            genre: None,
            genres: genre_parts,
            status,
            initialized: true,
            memo,
            original_language,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: i64,
    pub number: f64,
    #[serde(default)]
    pub title: Option<String>,
    pub created_at: String,
}

impl ChapterDto {
    pub(crate) fn into_schapter(self, manga_url: &str, is_duplicate: bool) -> SChapter {
        let name = self.build_chapter_name();
        let date_upload =
            DateTime::parse_from_rfc3339(&self.created_at).map_or(0, |dt| dt.timestamp_millis());
        let suffix = if is_duplicate {
            self.id.to_string()
        } else {
            format_kotlin_float(self.number)
        };
        let mut memo = Map::new();
        memo.insert("chapterId".to_owned(), json!(self.id));
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32"
        )]
        let chapter_number = if self.number.is_finite() {
            self.number as f32
        } else {
            -1.0
        };
        SChapter {
            url: format!("{manga_url}/{suffix}"),
            name,
            chapter_number,
            scanlator: None,
            date_upload,
            memo,
            number: Some(chapter_number_string(self.number)),
            ..Default::default()
        }
    }

    fn build_chapter_name(&self) -> String {
        let label = format!("Chapter {}", format_chapter_label(self.number));
        let Some(title) = self.title.as_deref() else {
            return label;
        };
        let target_bits = normalized_f64_bits(self.number);
        let contains_number = NUMBER_RE.as_ref().is_some_and(|re| {
            re.find_iter(title).any(|matched| {
                matched
                    .as_str()
                    .parse::<f64>()
                    .is_ok_and(|parsed| normalized_f64_bits(parsed) == target_bits)
            })
        });
        if contains_number {
            title.to_owned()
        } else {
            format!("{label} {title}")
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageDto {
    pub page_order: i32,
    pub webp_url: String,
    #[serde(default)]
    pub avif_url: Option<String>,
}

impl PageDto {
    pub(crate) fn into_page(self) -> Page {
        Page {
            index: self.page_order,
            url: String::new(),
            image_url: Some(self.avif_url.unwrap_or(self.webp_url)),
            music_key: None,
        }
    }
}

pub(crate) fn normalized_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    }
}

pub(crate) fn format_kotlin_float(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

pub(crate) fn format_chapter_label(value: f64) -> String {
    let formatted = format_kotlin_float(value);
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kotlin_float_formatting_preserves_decimal_point() {
        assert_eq!(format_kotlin_float(188.0), "188.0");
        assert_eq!(format_kotlin_float(187.5), "187.5");
        assert_eq!(format_chapter_label(188.0), "188");
        assert_eq!(format_chapter_label(187.5), "187.5");
    }

    #[test]
    fn chapter_name_matches_kotlin_rules() {
        let with_title = ChapterDto {
            id: 1,
            number: 188.0,
            title: Some("Coincidência".to_owned()),
            created_at: "2026-01-01T00:00:00.000Z".to_owned(),
        };
        assert_eq!(with_title.build_chapter_name(), "Chapter 188 Coincidência");

        let with_number_in_title = ChapterDto {
            id: 2,
            number: 178.0,
            title: Some("Capítulo 178".to_owned()),
            created_at: "2026-01-01T00:00:00.000Z".to_owned(),
        };
        assert_eq!(with_number_in_title.build_chapter_name(), "Capítulo 178");

        let without_title = ChapterDto {
            id: 3,
            number: 178.5,
            title: None,
            created_at: "2026-01-01T00:00:00.000Z".to_owned(),
        };
        assert_eq!(without_title.build_chapter_name(), "Chapter 178.5");
    }
}
