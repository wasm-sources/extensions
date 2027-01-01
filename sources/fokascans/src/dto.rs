use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const RECORDED_OFFSET_SECONDS: i32 = 7 * 3600;

#[derive(Deserialize)]
pub(crate) struct LibraryDto {
    pub library: Vec<EntryDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EntryDto {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub alt_titles: Vec<String>,
    pub cover: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub status: Option<String>,
    pub synopsis: Option<String>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub number: Option<String>,
    pub title: Option<String>,
    pub released_at: Option<String>,
    #[serde(default)]
    pub pages: Vec<String>,
}

impl EntryDto {
    #[must_use]
    pub(crate) fn is_readable(&self) -> bool {
        self.kind == "manga" || self.kind == "sbs"
    }

    #[must_use]
    pub(crate) fn path(&self) -> String {
        let section = if self.kind == "sbs" { "sbs" } else { "manga" };
        format!("/{section}/{}", self.id)
    }

    #[must_use]
    pub(crate) fn matches(&self, query: &str) -> bool {
        let needle = query.trim().to_lowercase();
        self.alt_titles
            .iter()
            .chain(std::iter::once(&self.title))
            .any(|title| title.to_lowercase().contains(&needle))
    }

    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.path(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover.clone(),
            author: None,
            artist: None,
            description: self.description(),
            alt_titles: self.alt_titles.clone(),
            genre: non_empty(self.tags.join(", ")),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_schapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters: Vec<&ChapterDto> = self.chapters.iter().collect();
        chapters.sort_by(|a, b| {
            b.number_value()
                .partial_cmp(&a.number_value())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        chapters
            .into_iter()
            .map(|chapter| {
                Ok(SChapter {
                    url: format!("{}/{}", self.path(), chapter.id),
                    name: chapter.name(self.kind == "sbs")?,
                    chapter_number: chapter.number_value().unwrap_or(-1.0),
                    number: chapter
                        .number
                        .as_deref()
                        .and_then(|value| value.trim().parse::<f64>().ok())
                        .filter(|value| value.is_finite())
                        .map(ext_common::metadata::chapter_number_string),
                    scanlator: None,
                    date_upload: release_millis(chapter.released_at.as_deref()),
                    memo: Map::new(),
                    ..Default::default()
                })
            })
            .collect()
    }

    pub(crate) fn pages(&self, chapter_id: &str) -> Result<&[String], SourceError> {
        self.chapters
            .iter()
            .find(|chapter| chapter.id == chapter_id)
            .map(|chapter| chapter.pages.as_slice())
            .ok_or_else(no_element)
    }

    fn description(&self) -> Option<String> {
        let mut markdown = MarkdownDescription::default();
        if let Some(synopsis) = self.synopsis.as_deref() {
            markdown.description_text(synopsis);
        }
        markdown.alt_titles(&self.alt_titles, "Alternative Names");
        markdown.build()
    }
}

impl ChapterDto {
    fn number_value(&self) -> Option<f32> {
        self.number.as_deref()?.trim().parse().ok()
    }

    fn name(&self, sbs: bool) -> Result<String, SourceError> {
        if sbs {
            return self.title.clone().ok_or_else(no_element);
        }
        let mut name = match self.number.as_deref() {
            Some(number) => format!("Cap. {number}"),
            None => "Capítulo".to_owned(),
        };
        if let Some(title) = self.title.as_deref() {
            name.push_str(": ");
            name.push_str(title);
        }
        Ok(name)
    }
}

fn no_element() -> SourceError {
    SourceError::Other("Collection contains no element matching the predicate.".to_owned())
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn status_code(status: Option<&str>) -> i32 {
    let lowered = status.unwrap_or_default().to_lowercase();
    if lowered.contains("emisión") {
        STATUS_ONGOING
    } else if lowered.contains("finalizado") {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    }
}

fn release_millis(released_at: Option<&str>) -> i64 {
    released_at
        .and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| {
            FixedOffset::east_opt(RECORDED_OFFSET_SECONDS)?
                .from_local_datetime(&midnight)
                .single()
        })
        .map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_dates_start_at_midnight_in_the_recording_zone() {
        assert_eq!(release_millis(Some("2026-12-03")), 1_796_230_800_000);
        assert_eq!(release_millis(Some("2026-13-03")), 0);
        assert_eq!(release_millis(None), 0);
    }

    #[test]
    fn status_words_map_to_status_codes() {
        assert_eq!(status_code(Some("En emisión")), STATUS_ONGOING);
        assert_eq!(status_code(Some("FINALIZADO")), STATUS_COMPLETED);
        assert_eq!(status_code(Some("Pausado")), STATUS_UNKNOWN);
        assert_eq!(status_code(None), STATUS_UNKNOWN);
    }

    #[test]
    fn chapter_names_follow_the_number_and_title() {
        let chapter = |number: Option<&str>, title: Option<&str>| ChapterDto {
            id: "1".to_owned(),
            number: number.map(str::to_owned),
            title: title.map(str::to_owned),
            released_at: None,
            pages: Vec::new(),
        };
        assert_eq!(
            chapter(Some("12"), Some("Inicio")).name(false).ok(),
            Some("Cap. 12: Inicio".to_owned())
        );
        assert_eq!(
            chapter(None, None).name(false).ok(),
            Some("Capítulo".to_owned())
        );
        assert!(chapter(Some("3"), None).name(true).is_err());
    }
}
