use std::collections::HashSet;
use std::fmt::Write;

use chrono::DateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::escape_markdown;

const R2_ORIGIN: &str = "https://pub-3a1dddd315de495ba2d6c9a173eba726.r2.dev";

#[derive(Deserialize)]
pub(crate) struct SeriesDto {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub alt_title: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub release_year: Option<i32>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub warning_text: Option<String>,
    #[serde(default, rename = "series_editorial")]
    pub editorial: Option<EditorialDto>,
}

impl SeriesDto {
    pub(crate) fn to_manga(&self, image_origin: &str) -> SManga {
        let title = unescape_entities(&self.title).trim().to_owned();
        let author = dedup_join(
            self.author
                .as_deref()
                .unwrap_or_default()
                .split(" / ")
                .map(str::trim)
                .filter(|part| !part.is_empty()),
        );
        let artist = self
            .artist
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned);
        let thumbnail_url = self
            .cover_url
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(|url| to_media_url(url, image_origin));
        let kind = self.kind.as_deref().unwrap_or_default();
        let kind_label = (!kind.trim().is_empty()).then(|| capitalize_first(kind));
        let genres = self.genres.as_deref().unwrap_or_default();
        let genre = dedup_join(
            kind_label
                .as_deref()
                .into_iter()
                .chain(genres.iter().map(String::as_str)),
        )
        .unwrap_or_default();
        let alt_titles: Vec<String> = self
            .alt_title
            .as_deref()
            .filter(|value| !value.trim().is_empty() && *value != title)
            .map(str::to_owned)
            .into_iter()
            .collect();
        let year = self.release_year.map(|value| value.to_string());
        let publisher = self
            .editorial
            .as_ref()
            .and_then(|editorial| editorial.profile.as_ref())
            .and_then(|profile| profile.publisher.as_deref())
            .filter(|value| !value.trim().is_empty());
        let warning = self
            .warning_text
            .as_deref()
            .filter(|value| !value.trim().is_empty());
        let status = match self.status.as_deref().unwrap_or_default() {
            "Finalizado" => 2,
            "Próximamente" => 8,
            _ => 1,
        };
        let update_strategy = if kind == "oneshot" {
            UpdateStrategy::OnlyFetchOnce
        } else {
            UpdateStrategy::AlwaysUpdate
        };
        SManga {
            url: self.id.clone(),
            title: Some(title),
            thumbnail_url,
            author,
            artist,
            genre: Some(genre),
            alt_titles,
            extra_info: [
                ("Año", year),
                ("Editorial", publisher.map(str::to_owned)),
                ("Advertencia", warning.map(str::to_owned)),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            description: self
                .synopsis
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(escape_markdown),
            status,
            update_strategy,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: String,
    pub series_id: String,
    pub number: f64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub publish_at: Option<String>,
    pub created_at: String,
}

impl ChapterDto {
    pub(crate) fn date(&self) -> i64 {
        let raw = self.publish_at.as_deref().unwrap_or(&self.created_at);
        DateTime::parse_from_rfc3339(raw).map_or(0, |dt| dt.timestamp_millis())
    }

    pub(crate) fn to_chapter(&self, volume: Option<i32>) -> SChapter {
        let display_number = format_number(self.number);
        let mut memo = Map::new();
        memo.insert(
            "path".to_owned(),
            Value::String(format!("/leer/{}/{display_number}", self.series_id)),
        );
        let title = self.title.as_deref().unwrap_or_default();
        let mut name = String::new();
        if let Some(vol) = volume {
            let _formatted = write!(name, "Vol. {vol} · ");
        }
        if title.trim().is_empty() {
            let _formatted = write!(name, "Capítulo {display_number}");
        } else {
            name.push_str(title);
        }
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "chapter numbers fit in f32 matching SChapter"
        )]
        let chapter_number = self.number as f32;
        SChapter {
            url: self.id.clone(),
            name,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            volume: volume.map(|v| v.to_string()),
            chapter_number,
            scanlator: None,
            date_upload: self.date(),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub image_url: String,
}

#[derive(Deserialize)]
pub(crate) struct EditorialDto {
    #[serde(default)]
    pub profile: Option<EditorialProfileDto>,
    #[serde(default)]
    pub volumes: Option<Vec<VolumeDto>>,
}

impl EditorialDto {
    pub(crate) fn volume_for(&self, chapter: f64) -> Option<i32> {
        let mut seen = HashSet::new();
        let mut ordered: Vec<&VolumeDto> = self
            .volumes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|volume| volume.number > 0 && seen.insert(volume.number))
            .collect();
        ordered.sort_by_key(|volume| volume.number);
        ordered
            .iter()
            .find(|volume| volume.chapter_numbers.contains(&chapter))
            .or_else(|| ordered.iter().find(|volume| volume.includes(chapter)))
            .map(|volume| volume.number)
    }
}

#[derive(Deserialize)]
pub(crate) struct EditorialProfileDto {
    #[serde(default)]
    pub publisher: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct VolumeDto {
    pub number: i32,
    #[serde(default, rename = "chapterNumbers")]
    pub chapter_numbers: Vec<f64>,
    #[serde(default, rename = "chapterFrom")]
    pub chapter_from: Option<f64>,
    #[serde(default, rename = "chapterTo")]
    pub chapter_to: Option<f64>,
    #[serde(default, rename = "excludedChapterNumbers")]
    pub excluded_chapter_numbers: Vec<f64>,
}

impl VolumeDto {
    fn includes(&self, chapter: f64) -> bool {
        let (Some(from), Some(to)) = (self.chapter_from, self.chapter_to) else {
            return false;
        };
        chapter >= from && chapter <= to && !self.excluded_chapter_numbers.contains(&chapter)
    }
}

pub(crate) fn to_media_url(url: &str, image_origin: &str) -> String {
    if let Some(rest) = url.strip_prefix(R2_ORIGIN)
        && rest.starts_with('/')
    {
        format!("{image_origin}{rest}")
    } else {
        url.to_owned()
    }
}

fn format_number(number: f64) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn dedup_join<'a>(items: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut seen = HashSet::new();
    let kept: Vec<&str> = items
        .into_iter()
        .filter(|item| seen.insert(*item))
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(", "))
    }
}

fn capitalize_first(input: &str) -> String {
    let mut chars = input.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(input.len());
    for upper in first.to_uppercase() {
        out.push(upper);
    }
    out.push_str(chars.as_str());
    out
}

pub(crate) fn unescape_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        if let Some(decoded) = decode_entity(&tail[1..end]) {
            out.push(decoded);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(code);
    }
    let ch = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => return None,
    };
    Some(ch)
}
