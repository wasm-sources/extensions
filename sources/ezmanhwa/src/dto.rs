use std::sync::LazyLock;

use chrono::NaiveDateTime;
use ext_common::api::{ChapterThumbnail, ContentAccess, SChapter, SManga};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use regex::Regex;
use serde::Deserialize;

use crate::html::jsoup_doc_text;

static CHAPTER_PREFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?i)(chapter|ch\.?|episode|ep\.?)\s*.*$").ok());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesListDto {
    pub data: Vec<SeriesDto>,
    pub total_pages: i32,
    #[serde(rename = "current")]
    pub current_page: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    pub cover: Option<String>,
    #[serde(rename = "type")]
    pub series_type: Option<String>,
    pub status: Option<String>,
    pub alternative_titles: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub genres: Option<Vec<GenreDto>>,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterListDto {
    pub data: Vec<ChapterDto>,
    #[serde(default = "default_page")]
    pub total_pages: i32,
    #[serde(rename = "current", default = "default_page")]
    pub current_page: i32,
}

const fn default_page() -> i32 {
    1
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub slug: String,
    pub number: Option<f64>,
    pub title: Option<String>,
    pub requires_purchase: Option<bool>,
    pub created_at: Option<String>,
    pub became_free_at: Option<String>,
    pub cover: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageListDto {
    pub images: Option<Vec<ImageDto>>,
    pub requires_purchase: Option<bool>,
    pub total_images: Option<i32>,
}

#[derive(Deserialize)]
pub(crate) struct ImageDto {
    pub url: String,
}

fn trimmed_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut desc = String::new();
        if let Some(raw_desc) = self.description.as_deref() {
            desc.push_str(&jsoup_doc_text(raw_desc));
        }
        if let Some(alt) = self.alternative_titles.as_deref()
            && !alt.trim().is_empty()
        {
            desc.push_str("\n\nAlternative Titles: ");
            desc.push_str(alt);
        }
        let description = trimmed_non_empty(Some(&desc));
        let alt_titles = trimmed_non_empty(self.alternative_titles.as_deref())
            .filter(|alt| !alt.eq_ignore_ascii_case(self.title.trim()))
            .into_iter()
            .collect();
        let genre = self.genres.as_ref().map(|items| {
            items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
        let status = match self.status.as_deref() {
            Some("ONGOING" | "MASS_RELEASED") => 1,
            Some("COMPLETED") => 2,
            Some("DROPPED") => 5,
            Some("HIATUS") => 6,
            _ => 0,
        };
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            author: trimmed_non_empty(self.author.as_deref()),
            artist: trimmed_non_empty(self.artist.as_deref()),
            description,
            genre,
            status,
            alt_titles,
            original_language: self
                .series_type
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            ..SManga::default()
        }
    }
}

fn format_chapter_number(number: f64) -> String {
    if (number % 1.0).abs() == 0.0 && number.is_finite() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Preserve the upstream numeric rounding and conversion rules"
        )]
        let int_value = number as i32;
        int_value.to_string()
    } else {
        number.to_string()
    }
}

fn is_chapter_title(title: &str, num_str: &str) -> bool {
    title.contains(num_str)
        && CHAPTER_PREFIX_RE
            .as_ref()
            .is_some_and(|re| re.is_match(title))
}

pub(crate) fn format_chapter_name(
    number: Option<f64>,
    title: Option<&str>,
    requires_purchase: Option<bool>,
) -> String {
    let _ = requires_purchase;
    let prefix = "";
    let num_str = number.map_or_else(String::new, format_chapter_number);
    let parsed_title = title.map(str::trim).filter(|text| !text.is_empty());
    let chapter_name = if num_str.is_empty() {
        parsed_title.unwrap_or("Chapter").to_owned()
    } else {
        match parsed_title {
            None => format!("Chapter {num_str}"),
            Some(t) if t == num_str => format!("Chapter {num_str}"),
            Some(t) if is_chapter_title(t, &num_str) => t.to_owned(),
            Some(t) if t.starts_with('-') || t.starts_with(':') => {
                format!("Chapter {num_str} {t}")
            }
            Some(t) => format!("Chapter {num_str} - {t}"),
        }
    };
    format!("{prefix}{chapter_name}")
}

#[must_use]
pub(crate) fn parse_iso_date(date: Option<&str>) -> i64 {
    let Some(raw) = date else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.fZ")
        .map_or(0, |dt| dt.and_utc().timestamp_millis())
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, series_slug: &str) -> SChapter {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Preserve the upstream numeric rounding and conversion rules"
        )]
        let chapter_number = self.number.map_or(-1.0_f32, |n| n as f32);
        let date_str = self
            .became_free_at
            .as_deref()
            .or(self.created_at.as_deref());
        SChapter {
            url: format!("series/{series_slug}/chapters/{}", self.slug),
            name: format_chapter_name(self.number, self.title.as_deref(), self.requires_purchase),
            chapter_number,
            date_upload: parse_iso_date(date_str),
            thumbnail: self
                .cover
                .as_deref()
                .and_then(|url| ChapterThumbnail::clamped(url, 1.0)),
            number: Some(chapter_number_string(self.number.unwrap_or(f64::NAN))),
            content_access: if self.requires_purchase == Some(true) {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            ..SChapter::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_chapter_names_like_kotlin() {
        assert_eq!(
            format_chapter_name(Some(69.0), Some("Side Story 3"), None),
            "Chapter 69 - Side Story 3"
        );
        assert_eq!(format_chapter_name(Some(12.5), None, None), "Chapter 12.5");
        assert_eq!(format_chapter_name(Some(5.0), Some("5"), None), "Chapter 5");
        assert_eq!(
            format_chapter_name(Some(5.0), Some("Chapter 5: Awakening"), None),
            "Chapter 5: Awakening"
        );
        assert_eq!(format_chapter_name(Some(5.0), Some("Ep. 5"), None), "Ep. 5");
        assert_eq!(
            format_chapter_name(Some(5.0), Some("- Bonus"), None),
            "Chapter 5 - Bonus"
        );
        assert_eq!(
            format_chapter_name(Some(5.0), Some(": Prologue"), None),
            "Chapter 5 : Prologue"
        );
        assert_eq!(format_chapter_name(None, None, Some(true)), "Chapter");
        assert_eq!(
            format_chapter_name(None, Some("Special"), Some(true)),
            "Special"
        );
    }

    #[test]
    fn parses_iso_utc_timestamps() {
        assert_eq!(
            parse_iso_date(Some("2026-10-04T15:26:49.470Z")),
            1_791_127_609_470
        );
        assert_eq!(parse_iso_date(None), 0);
        assert_eq!(parse_iso_date(Some("not-a-date")), 0);
    }

    #[test]
    fn maps_series_status_and_description() {
        let dto = SeriesDto {
            slug: "test-slug".to_owned(),
            title: "Test".to_owned(),
            cover: Some("https://cdn.example/cover.webp".to_owned()),
            series_type: Some("MANHWA".to_owned()),
            status: Some("MASS_RELEASED".to_owned()),
            alternative_titles: Some("Alt Title".to_owned()),
            description: Some("<p>Hello</p><p>World</p>".to_owned()),
            author: Some("  Alice  ".to_owned()),
            artist: Some("   ".to_owned()),
            genres: Some(vec![
                GenreDto {
                    name: "Action".to_owned(),
                },
                GenreDto {
                    name: "Drama".to_owned(),
                },
            ]),
        };
        let manga = dto.to_smanga();
        assert_eq!(manga.status, 1);
        assert_eq!(manga.author.as_deref(), Some("Alice"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.genre.as_deref(), Some("Action, Drama"));
        assert_eq!(
            manga.description.as_deref(),
            Some("Hello World\n\nAlternative Titles: Alt Title")
        );
    }
}
