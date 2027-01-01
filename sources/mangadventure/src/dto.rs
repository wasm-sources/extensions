use std::fmt::Write;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_LICENSED: i32 = 3;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct Results<T> {
    pub results: Vec<T>,
}

#[derive(Deserialize)]
pub(crate) struct Paginator<T> {
    pub last: bool,
    pub results: Vec<T>,
}

#[derive(Deserialize)]
pub(crate) struct MaPage {
    pub image: String,
    pub number: i32,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub id: i32,
    pub number: f64,
    #[serde(default)]
    pub volume: Option<i32>,
    pub published: String,
    #[serde(rename = "final")]
    pub is_final: bool,
    pub groups: Vec<String>,
    pub full_title: String,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    pub slug: String,
    pub title: String,
    pub cover: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub licensed: Option<bool>,
    #[serde(default)]
    pub aliases: Option<Vec<String>>,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
    #[serde(default)]
    pub artists: Option<Vec<String>>,
    #[serde(default)]
    pub categories: Option<Vec<String>>,
}

impl Series {
    #[must_use]
    pub(crate) fn into_manga(self) -> SManga {
        let mut description = self.description.unwrap_or_default();
        if let Some(aliases) = self.aliases.as_ref()
            && !aliases.is_empty()
        {
            let _formatted = write!(
                description,
                "\n\nAlternative titles:\n{}",
                aliases.join("\n")
            );
        }
        let title_trimmed = self.title.trim();
        let mut alt_titles = Vec::new();
        for alias in self.aliases.unwrap_or_default() {
            let trimmed = alias.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !alt_titles
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
        let status = if self.licensed == Some(true) {
            STATUS_LICENSED
        } else {
            match self.status.as_deref() {
                Some("completed") => STATUS_COMPLETED,
                Some("ongoing") => STATUS_ONGOING,
                Some("hiatus") => STATUS_ON_HIATUS,
                Some("canceled") => STATUS_CANCELLED,
                _ => STATUS_UNKNOWN,
            }
        };
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: Some(self.cover),
            description: Some(description),
            alt_titles,
            author: self.authors.map(|list| list.join(", ")),
            artist: self.artists.map(|list| list.join(", ")),
            genre: self.categories.map(|list| list.join(", ")),
            status,
            ..SManga::default()
        }
    }
}

impl Chapter {
    pub(crate) fn into_chapter(self) -> Result<SChapter, SourceError> {
        let date_upload = self.published.parse::<i64>().map_err(|error| {
            SourceError::Other(format!(
                "invalid chapter timestamp '{}': {error}",
                self.published
            ))
        })?;
        let name = if self.is_final {
            format!("{} [END]", self.full_title)
        } else {
            self.full_title
        };
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 for pre-1.7 compatibility"
        )]
        let chapter_number = if self.number.is_finite() {
            self.number as f32
        } else {
            -1.0
        };
        Ok(SChapter {
            url: self.id.to_string(),
            name,
            chapter_number,
            number: Some(chapter_number_string(self.number)),
            volume: self.volume.map(|value| value.to_string()),
            date_upload,
            scanlator: Some(self.groups.join(", ")),
            ..SChapter::default()
        })
    }
}

impl MaPage {
    #[must_use]
    pub(crate) fn into_page(self) -> Page {
        Page {
            index: self.number,
            url: String::new(),
            image_url: Some(self.image),
            music_key: None,
        }
    }
}

pub(crate) fn parse_mangas_page(body: &str) -> Result<MangasPage, SourceError> {
    let paginator: Paginator<Series> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid series paginator json: {error}")))?;
    Ok(MangasPage {
        mangas: paginator
            .results
            .into_iter()
            .map(Series::into_manga)
            .collect(),
        has_next_page: !paginator.last,
    })
}

pub(crate) fn parse_series(body: &str) -> Result<SManga, SourceError> {
    let series: Series = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))?;
    Ok(series.into_manga())
}

pub(crate) fn parse_chapters(body: &str) -> Result<Vec<SChapter>, SourceError> {
    let wrapper: Results<Chapter> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid chapters json: {error}")))?;
    wrapper
        .results
        .into_iter()
        .map(Chapter::into_chapter)
        .collect()
}

pub(crate) fn parse_pages(body: &str) -> Result<Vec<Page>, SourceError> {
    let wrapper: Results<MaPage> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid pages json: {error}")))?;
    Ok(wrapper.results.into_iter().map(MaPage::into_page).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_formats_aliases_and_status() {
        let json = r#"{
            "slug": "test",
            "title": "Test",
            "cover": "https://example.com/c.png",
            "description": "Summary.",
            "status": "canceled",
            "licensed": false,
            "aliases": ["Alt 1", "Alt 2"],
            "authors": ["A", "B"],
            "artists": ["C"],
            "categories": ["Drama", "Sci-Fi"]
        }"#;
        let manga = parse_series(json).unwrap();
        assert_eq!(
            manga.description.as_deref(),
            Some("Summary.\n\nAlternative titles:\nAlt 1\nAlt 2")
        );
        assert_eq!(manga.author.as_deref(), Some("A, B"));
        assert_eq!(manga.artist.as_deref(), Some("C"));
        assert_eq!(manga.genre.as_deref(), Some("Drama, Sci-Fi"));
        assert_eq!(manga.status, STATUS_CANCELLED);
    }

    #[test]
    fn licensed_overrides_status() {
        let json = r#"{
            "slug": "lic",
            "title": "Lic",
            "cover": "https://example.com/c.png",
            "status": "ongoing",
            "licensed": true
        }"#;
        let manga = parse_series(json).unwrap();
        assert_eq!(manga.status, STATUS_LICENSED);
        assert_eq!(manga.description.as_deref(), Some(""));
    }

    #[test]
    fn chapter_appends_end_marker_when_final() {
        let json = r#"{"results":[{
            "id": 42,
            "number": 10.5,
            "published": "1574871689000",
            "final": true,
            "groups": ["G1", "G2"],
            "full_title": "Ch. 10.5: Finale"
        }]}"#;
        let chapters = parse_chapters(json).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "42");
        assert_eq!(chapters.first().unwrap().name, "Ch. 10.5: Finale [END]");
        assert_eq!(chapters.first().unwrap().date_upload, 1_574_871_689_000);
        assert_eq!(
            chapters.first().unwrap().scanlator.as_deref(),
            Some("G1, G2")
        );
    }
}
