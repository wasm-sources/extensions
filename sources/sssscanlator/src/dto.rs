use chrono::{DateTime, NaiveDate};
use ext_common::api::{Page, SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListDto {
    #[serde(default)]
    pub series: Vec<SeriesDto>,
    #[serde(default)]
    pub has_next_page: bool,
}

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub cover: Option<String>,
}

impl SeriesDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/obra/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: non_blank(self.cover.as_deref()),
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: STATUS_UNKNOWN,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

impl MangaDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/obra/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: non_blank(self.cover.as_deref()),
            author: non_blank(self.author.as_deref()),
            artist: non_blank(self.artist.as_deref()),
            description: non_blank(self.description.as_deref()),
            genre: (!self.genres.is_empty()).then(|| self.genres.join(", ")),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    #[must_use]
    pub(crate) fn chapter_list(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug))
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub number: f64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub release_at: Option<String>,
}

impl ChapterDto {
    #[must_use]
    pub(crate) fn to_schapter(&self, manga_slug: &str) -> SChapter {
        let label = number_label(self.number);
        let name = non_blank(self.title.as_deref()).unwrap_or_else(|| format!("Capítulo {label}"));
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(manga_slug.to_owned()));
        memo.insert("number".to_owned(), Value::String(label));
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number: to_f32(self.number),
            scanlator: None,
            date_upload: release_millis(self.release_at.as_deref(), self.release_date.as_deref()),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesDto {
    #[serde(default)]
    pub pages: Vec<String>,
}

impl PagesDto {
    #[must_use]
    pub(crate) fn to_pages(&self) -> Vec<Page> {
        self.pages
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
                music_key: None,
            })
            .collect()
    }
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_uppercase).as_deref() {
        Some("ONGOING") => STATUS_ONGOING,
        Some("COMPLETED") => STATUS_COMPLETED,
        Some("HIATUS") => STATUS_ON_HIATUS,
        Some("CANCELED" | "CANCELLED") => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn number_label(number: f64) -> String {
    if number.fract() == 0.0 {
        format!("{number:.0}")
    } else {
        format!("{number}")
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers are stored as f32 by the host, as Kotlin's toFloat does"
)]
fn to_f32(number: f64) -> f32 {
    number as f32
}

fn release_millis(release_at: Option<&str>, release_date: Option<&str>) -> i64 {
    let instant = release_at
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|instant| instant.timestamp_millis())
        .filter(|millis| *millis != 0);
    instant
        .or_else(|| release_date.and_then(day_millis))
        .unwrap_or(0)
}

fn day_millis(text: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(text, "%d/%m/%Y").ok()?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    Some(midnight.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_numbers_have_no_decimal_label() {
        assert_eq!(number_label(12.0), "12");
        assert_eq!(number_label(12.5), "12.5");
    }

    #[test]
    fn release_dates_fall_back_from_the_iso_instant() {
        assert_eq!(release_millis(Some("1970-01-01T00:00:01.500Z"), None), 1500);
        assert_eq!(release_millis(None, Some("02/01/1970")), 86_400_000);
        assert_eq!(release_millis(Some("bad"), Some("bad")), 0);
    }
}
