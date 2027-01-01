use chrono::{DateTime, Utc};
use serde::Deserialize;

use ext_common::api::{SChapter, SManga, UpdateStrategy};

use crate::filters::genre_name;
use crate::markdown::MarkdownDescription;

const DATE_FORMAT: &str = "%b %-d, %Y";

#[derive(Deserialize)]
pub(crate) struct Card {
    slug: String,
    title: String,
    cover: Option<String>,
}

impl Card {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: self.cover.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ListPayload {
    items: Vec<Card>,
    #[serde(rename = "hasNext")]
    has_next: bool,
}

impl ListPayload {
    pub(crate) fn to_mangas_page(&self) -> (Vec<SManga>, bool) {
        (
            self.items.iter().map(Card::to_smanga).collect(),
            self.has_next,
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    number: String,
    name: String,
    #[serde(rename = "publishedAt")]
    published_at: i64,
}

impl Chapter {
    pub(crate) fn to_schapter(&self, slug: &str) -> SChapter {
        SChapter {
            url: format!("{slug}/{}", self.number),
            name: self.name.clone(),
            number: Some(ext_common::metadata::chapter_number_string(
                self.number.parse::<f64>().unwrap_or(f64::NAN),
            )),
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            scanlator: None,
            date_upload: self.published_at,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct Rating {
    avg: f64,
    count: i64,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    slug: String,
    title: String,
    cover: Option<String>,
    status: String,
    #[serde(rename = "lastChapter")]
    last_chapter: Option<String>,
    #[serde(rename = "altTitles")]
    alt_titles: Vec<String>,
    description: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    genres: Vec<String>,
    authors: Vec<String>,
    #[serde(rename = "releaseYear")]
    release_year: Option<i32>,
    #[serde(rename = "completedYear")]
    completed_year: Option<i32>,
    rating: Rating,
    #[serde(rename = "chapterCount")]
    chapter_count: i64,
    #[serde(rename = "lastAt")]
    last_at: i64,
    pub chapters: Vec<Chapter>,
}

impl Series {
    pub(crate) fn to_smanga(&self) -> SManga {
        let author = self.authors.join(", ");
        let mut names: Vec<String> = Vec::new();
        if let Some(kind) = self
            .kind
            .as_deref()
            .and_then(capitalize_first)
            .filter(|kind| !kind.is_empty())
        {
            names.push(kind);
        }
        names.extend(self.genres.iter().map(|genre| genre_name(genre)));
        let genre = names.join(", ");
        let mut description = MarkdownDescription::default();
        description.rating(
            (self.rating.avg > 0.0).then_some(self.rating.avg),
            5.0,
            (self.rating.count > 0).then_some(self.rating.count),
        );
        description.info(&[
            (self.chapter_count > 0).then(|| format!("{} chapters", self.chapter_count)),
            self.years(),
            self.last_chapter
                .as_ref()
                .map(|chapter| format!("Latest: Chapter {chapter}")),
            (self.last_at > 0)
                .then(|| format_date(self.last_at))
                .flatten(),
        ]);
        description.separator();
        description.description(Some(&self.description));
        description.alt_titles(&self.alt_titles, "Alternative Names");
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            artist: None,
            author: (!author.is_empty()).then_some(author),
            description: description.build(),
            alt_titles: self.alt_titles.clone(),
            genres: names,
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: (self.rating.avg > 0.0)
                .then(|| {
                    ext_common::metadata::rating_from_scale(
                        self.rating.avg,
                        5.0,
                        i32::try_from(self.rating.count).ok().filter(|v| *v > 0),
                    )
                })
                .flatten(),
            genre: Some(genre),
            status: match self.status.to_lowercase().as_str() {
                "ongoing" => 1,
                "completed" => 2,
                "hiatus" => 6,
                "cancelled" | "canceled" => 5,
                _ => 0,
            },
            thumbnail_url: self.cover.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    fn years(&self) -> Option<String> {
        match (self.release_year, self.completed_year) {
            (Some(release), Some(completed)) if completed != release => {
                Some(format!("{release}–{completed}"))
            }
            (Some(release), _) => Some(release.to_string()),
            _ => None,
        }
    }
}

fn capitalize_first(value: &str) -> Option<String> {
    let mut chars = value.chars();
    let first = chars.next()?;
    Some(format!("{}{}", first.to_uppercase(), chars.as_str()))
}

fn format_date(timestamp_ms: i64) -> Option<String> {
    let moment: DateTime<Utc> = DateTime::from_timestamp_millis(timestamp_ms)?;
    moment.format(DATE_FORMAT).to_string().into()
}

#[derive(Deserialize)]
pub(crate) struct Pages {
    pages: Vec<String>,
}

impl Pages {
    pub(crate) fn to_pages(&self) -> Vec<ext_common::api::Page> {
        self.pages
            .iter()
            .enumerate()
            .map(|(index, url)| ext_common::api::Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_formatted_in_english_and_utc() {
        assert_eq!(
            format_date(1_791_655_906_947).unwrap_or_default(),
            "Oct 10, 2026"
        );
    }
}
