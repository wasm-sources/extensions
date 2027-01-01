use chrono::DateTime;
use ext_common::api::{ContentAccess, ExtraInfo, SChapter, SManga, UpdateStrategy};
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::markdown::build_description;

pub(crate) const MEMO_CHAPTER_ID: &str = "chapterId";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    title: String,
    slug: String,
    cover: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn into_smanga(self, base: &Url) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover.as_deref().and_then(|c| to_cover_url(c, base)),
            artist: None,
            author: None,
            description: None,
            genre: genre_of(self.manga_type.as_deref(), &self.genres),
            status: status_of(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    title: String,
    slug: String,
    cover: Option<String>,
    description: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    alt_titles: Option<String>,
    release_year: Option<i32>,
    pub chapters: Vec<ChapterDto>,
}

impl MangaDetailsDto {
    #[must_use]
    pub(crate) fn to_smanga(&self, base: &Url) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.as_deref().and_then(|c| to_cover_url(c, base)),
            author: trim_non_empty(self.author.as_deref()),
            artist: trim_non_empty(self.artist.as_deref()),
            genre: genre_of(self.manga_type.as_deref(), &self.genres),
            status: status_of(self.status.as_deref()),
            description: build_description(
                self.release_year,
                self.description.as_deref(),
                self.alt_titles.as_deref(),
            ),
            alt_titles: clean_alt_titles(self.alt_titles.as_deref(), &self.title),
            extra_info: self.release_year.map_or_default(|year| {
                vec![ExtraInfo {
                    label: "Released".to_owned(),
                    value: year.to_string(),
                }]
            }),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i32,
    chapter_number: f64,
    pub is_locked: bool,
    released_at: Option<String>,
    created_at: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let number_str = format_chapter_number(self.chapter_number);
        let date_str = self
            .released_at
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.created_at.as_deref());
        let mut memo = Map::new();
        memo.insert(MEMO_CHAPTER_ID.to_owned(), Value::from(self.id));
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 for pre-1.7 compatibility"
        )]
        let chapter_number = if self.chapter_number.is_finite() {
            self.chapter_number as f32
        } else {
            -1.0
        };
        SChapter {
            url: format!("/manga/{manga_slug}/chapter-{number_str}"),
            name: format!("Chapter {number_str}"),
            chapter_number,
            number: Some(chapter_number_string(self.chapter_number)),
            content_access: if self.is_locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            scanlator: None,
            date_upload: parse_instant(date_str),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    #[serde(default)]
    pub content: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenreDto {
    pub title: String,
}

fn trim_non_empty(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn clean_alt_titles(raw: Option<&str>, title: &str) -> Vec<String> {
    let title_trimmed = title.trim();
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(title_trimmed))
        .map(str::to_owned)
        .into_iter()
        .collect()
}

fn format_chapter_number(number: f64) -> String {
    let s = number.to_string();
    s.strip_suffix(".0").unwrap_or(&s).to_owned()
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn titlecase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = first.to_uppercase().collect::<String>();
            out.push_str(chars.as_str());
            out
        }
    }
}

fn genre_of(manga_type: Option<&str>, genres: &[String]) -> Option<String> {
    let mut parts = Vec::with_capacity(genres.len() + usize::from(manga_type.is_some()));
    if let Some(t) = manga_type {
        parts.push(titlecase_first(t));
    }
    parts.extend(genres.iter().cloned());
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn status_of(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        Some("cancelled" | "dropped") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

#[must_use]
pub(crate) fn to_upload_path(path: &str) -> String {
    if path.starts_with("http") || path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/uploads/{path}")
    }
}

#[must_use]
pub(crate) fn to_cover_url(cover: &str, base: &Url) -> Option<String> {
    let url = base.join(&to_upload_path(cover)).ok()?;
    if url.host_str() != Some("images.weserv.nl") {
        return Some(url.into());
    }
    let Some((_, raw_origin)) = url.query_pairs().find(|(k, _)| k == "url") else {
        return Some(url.into());
    };
    let origin = raw_origin.strip_prefix("ssl:").unwrap_or(&raw_origin);
    if origin.starts_with("http") {
        Some(origin.to_owned())
    } else {
        Some(format!("https://{origin}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_weserv_cover_urls() {
        let base = Url::parse("https://renascans.net").unwrap();
        assert_eq!(
            to_cover_url(
                "https://images.weserv.nl/?url=ssl:storage.renascans.net/uploads/covers/a.webp",
                &base
            )
            .as_deref(),
            Some("https://storage.renascans.net/uploads/covers/a.webp")
        );
        assert_eq!(
            to_cover_url("covers/a.webp", &base).as_deref(),
            Some("https://renascans.net/uploads/covers/a.webp")
        );
        assert_eq!(
            to_cover_url("/static/a.webp", &base).as_deref(),
            Some("https://renascans.net/static/a.webp")
        );
    }

    #[test]
    fn formats_chapter_numbers_and_statuses() {
        assert_eq!(format_chapter_number(32.0), "32");
        assert_eq!(format_chapter_number(32.5), "32.5");
        assert_eq!(status_of(Some("ONGOING")), STATUS_ONGOING);
        assert_eq!(status_of(Some("Completed")), STATUS_COMPLETED);
        assert_eq!(status_of(Some("hiatus")), STATUS_ON_HIATUS);
        assert_eq!(status_of(Some("dropped")), STATUS_CANCELLED);
        assert_eq!(status_of(None), STATUS_UNKNOWN);
    }

    #[test]
    fn parses_rfc3339_instants() {
        assert_eq!(
            parse_instant(Some("2026-09-19T12:01:42.139Z")),
            1_789_819_302_139
        );
        assert_eq!(parse_instant(Some("invalid")), 0);
        assert_eq!(parse_instant(None), 0);
    }
}
