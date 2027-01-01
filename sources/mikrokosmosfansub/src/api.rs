use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

const ISTANBUL_OFFSET_SECS: i32 = 3 * 3600;

#[derive(Deserialize)]
pub(crate) struct SeriesList {
    pub data: Vec<Series>,
}

#[derive(Deserialize)]
pub(crate) struct Series {
    pub slug: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub rating: f32,
    #[serde(default, rename = "isDraft")]
    pub is_draft: bool,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: Option<String>,
    #[serde(default, rename = "coverImage")]
    pub cover_image: Option<String>,
    #[serde(default)]
    pub synopsis: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
}

impl Series {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut genres = vec![self.kind.clone()];
        genres.extend(self.genres.iter().cloned());
        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            artist: self.artist.clone(),
            author: self.author.clone(),
            description: self.synopsis.clone(),
            genre: Some(genres.join(", ")),
            status: match self.status.as_deref() {
                Some("Devam Ediyor") => 1,
                Some("Tamamlandı") => 2,
                _ => 0,
            },
            thumbnail_url: self.cover_image.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub id: String,
    pub number: f32,
    #[serde(default, rename = "publishedDate")]
    pub published_date: Option<String>,
    pub title: String,
    #[serde(default)]
    pub images: Vec<String>,
}

impl Chapter {
    pub(crate) fn to_schapter(&self, slug: &str) -> SChapter {
        SChapter {
            url: format!("{slug}/{}", self.id),
            name: self.title.clone(),
            chapter_number: self.number,
            scanlator: None,
            date_upload: parse_date(self.published_date.as_deref()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn parse_date(date: Option<&str>) -> i64 {
    let Some(date) = date else {
        return 0;
    };
    let head: String = date.chars().take(10).collect();
    let Ok(naive) = NaiveDate::parse_from_str(&head, "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(ISTANBUL_OFFSET_SECS) else {
        return 0;
    };
    naive
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).earliest())
        .map_or(0, |stamp| stamp.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_the_start_of_the_day_in_istanbul() {
        assert_eq!(parse_date(Some("2026-11-10")), 1_794_258_000_000);
        assert_eq!(
            parse_date(Some("2026-11-10T18:08:15.084Z")),
            1_794_258_000_000
        );
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("10.11.2026")), 0);
    }
}
