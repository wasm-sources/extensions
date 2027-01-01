use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga, SourceError};
use serde::{Deserialize, Serialize};

use crate::{io, markdown::escape_markdown, other, query};

pub(crate) const READ_PATH: &str = "/read/";

#[derive(Deserialize)]
pub(crate) struct Work {
    slug: String,
    title: String,
    description: Option<String>,
    cover_url: Option<String>,
    alternative_title: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    demographic: Option<String>,
    scan: Option<Scan>,
    #[serde(default, rename = "work_genres")]
    genres: Vec<WorkGenre>,
}

#[derive(Deserialize)]
struct Scan {
    name: Option<String>,
}

#[derive(Deserialize)]
struct WorkGenre {
    genres: Option<Genre>,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
}

impl Work {
    pub(crate) fn manga(self) -> SManga {
        let mut genres = Vec::new();
        for genre in self
            .kind
            .iter()
            .chain(self.demographic.iter().filter(|name| *name != "NONE"))
            .chain(
                self.genres
                    .iter()
                    .filter_map(|entry| entry.genres.as_ref().map(|genre| &genre.name)),
            )
        {
            let name = humanize(genre);
            if !genres.contains(&name) {
                genres.push(name);
            }
        }
        let alt_titles = self.alternative_title.clone().into_iter().collect();
        let scan_name = self.scan.as_ref().and_then(|s| s.name.clone());
        let mut description = Vec::new();
        if let Some(text) = nonblank(self.description) {
            description.push(escape_markdown(text.trim()));
        }
        if let Some(title) = nonblank(self.alternative_title) {
            description.push(format!(
                "**Título alternativo:**\n- {}",
                escape_markdown(title.trim())
            ));
        }
        if let Some(scan) = nonblank(self.scan.and_then(|scan| scan.name)) {
            description.push(format!("**Scan:** {}", escape_markdown(scan.trim())));
        }
        SManga {
            url: self.slug,
            title: Some(self.title),
            author: nonblank(self.author),
            artist: nonblank(self.artist),
            thumbnail_url: nonblank(self.cover_url).as_deref().map(query::cover),
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            alt_titles,
            extra_info: [("Scan", scan_name)]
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
            description: (!description.is_empty()).then(|| description.join("\n\n")),
            genre: Some(genres.join(", ")),
            status: match self.status.as_deref() {
                Some("RELEASING") => 1,
                Some("COMPLETED") => 2,
                Some("HIATUS") => 6,
                Some("CANCELLED") => 5,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: String,
    number: Option<f64>,
    #[serde(rename = "chapter_label")]
    label: Option<String>,
    title: Option<String>,
    published_at: Option<String>,
}

impl Chapter {
    pub(crate) fn chapter(self, slug: &str) -> Result<SChapter, SourceError> {
        let (url, mut name) = if let Some(number) = self.number {
            let number = chapter_number(number);
            (
                format!("/capitulo/{slug}/{number}"),
                format!("Capítulo {number}"),
            )
        } else {
            (
                format!("{READ_PATH}{}", self.id),
                self.label
                    .ok_or_else(|| other("java.lang.NullPointerException: null"))?,
            )
        };
        if let Some(title) = nonblank(self.title) {
            name.push_str(" - ");
            name.push_str(&title);
        }
        Ok(SChapter {
            url,
            name,
            number: self.number.map(ext_common::metadata::chapter_number_string),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Only the legacy chapter_number field requires f32"
            )]
            chapter_number: self.number.map_or(-1.0, |v| v as f32),
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..SChapter::default()
        })
    }
}

fn chapter_number(number: f64) -> String {
    let magnitude = number.abs();
    if number == 0.0 || (0.001..10_000_000.0).contains(&magnitude) || !number.is_finite() {
        return number.to_string();
    }
    let scientific = format!("{number:E}");
    if let Some((mantissa, exponent)) = scientific.split_once('E')
        && !mantissa.contains('.')
    {
        return format!("{mantissa}.0E{exponent}");
    }
    scientific
}

#[derive(Deserialize)]
pub(crate) struct ChapterId {
    pub id: String,
}

#[derive(Serialize)]
pub(crate) struct ReadRequest<'a> {
    #[serde(rename = "chapterId")]
    pub chapter_id: &'a str,
}

#[derive(Deserialize)]
pub(crate) struct Reader {
    access: Access,
    chapter: Option<ReadChapter>,
}

#[derive(Deserialize)]
struct Access {
    allowed: bool,
}

#[derive(Deserialize, Default)]
struct ReadChapter {
    #[serde(default)]
    pages: Vec<String>,
}

impl Reader {
    pub(crate) fn pages(self, chapter_id: &str) -> Result<Vec<Page>, SourceError> {
        if !self.access.allowed {
            return Ok(Vec::new());
        }
        self.chapter
            .unwrap_or_default()
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, url)| {
                Ok(Page {
                    index: i32::try_from(index).map_err(other)?,
                    url: String::new(),
                    image_url: Some(format!("{url}#{chapter_id}/{index}")),
                    music_key: None,
                })
            })
            .collect()
    }

    pub(crate) fn page_url(self, index: i32) -> Result<String, SourceError> {
        let index = usize::try_from(index).map_err(|_error| io())?;
        self.chapter
            .and_then(|chapter| chapter.pages.into_iter().nth(index))
            .ok_or_else(io)
    }
}

fn nonblank(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn humanize(value: &str) -> String {
    value
        .split('_')
        .map(|word| {
            let lower = word.to_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers_keep_decimals_without_integral_suffixes() {
        assert_eq!(chapter_number(4.0), "4");
        assert_eq!(chapter_number(4.25), "4.25");
        assert_eq!(chapter_number(0.0001), "1.0E-4");
    }
}
