use chrono::DateTime;
use ext_common::api::{SManga, UpdateStrategy};
use serde::Deserialize;

const STATUS_ONGOING: i32 = 1;

#[derive(Deserialize)]
pub(crate) struct ComicResults {
    #[serde(default)]
    pub comicseries: Vec<Comic>,
}

#[derive(Deserialize)]
pub(crate) struct Comic {
    #[serde(default = "default_name")]
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    genres: Option<Vec<String>>,
    #[serde(default)]
    creators: Option<Vec<Creator>>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<CoverImage>,
    #[serde(default)]
    pub issues: Option<Vec<Chapter>>,
}

#[derive(Deserialize)]
pub(crate) struct CoverImage {
    #[serde(default, rename = "base_url")]
    base_url: Option<String>,
    #[serde(default, rename = "cover_sm")]
    cover_sm: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Creator {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    pub identifier: String,
    pub name: String,
    #[serde(rename = "datePublished")]
    pub date_published: String,
    #[serde(default)]
    pub stories: Option<Vec<Story>>,
}

#[derive(Deserialize)]
pub(crate) struct Story {
    #[serde(default, rename = "storyImage")]
    pub story_image: Option<StoryImage>,
}

#[derive(Deserialize)]
pub(crate) struct StoryImage {
    #[serde(default, rename = "base_url")]
    base_url: Option<String>,
    #[serde(default)]
    story: Option<String>,
}

pub(crate) const GENRE_PAIRS: &[(&str, &str)] = &[
    ("", ""),
    ("Action", "COMICSERIES_ACTION"),
    ("Comedy", "COMICSERIES_COMEDY"),
    ("Drama", "COMICSERIES_DRAMA"),
    ("Educational", "COMICSERIES_EDUCATIONAL"),
    ("Fantasy", "COMICSERIES_FANTASY"),
    ("Historical", "COMICSERIES_HISTORICAL"),
    ("Horror", "COMICSERIES_HORROR"),
    ("Inspirational", "COMICSERIES_INSPIRATIONAL"),
    ("Mystery", "COMICSERIES_MYSTERY"),
    ("Romance", "COMICSERIES_ROMANCE"),
    ("Sci-Fi", "COMICSERIES_SCI_FI"),
    ("Slice Of Life", "COMICSERIES_SLICE_OF_LIFE"),
    ("Superhero", "COMICSERIES_SUPERHERO"),
    ("Supernatural", "COMICSERIES_SUPERNATURAL"),
    ("Wholesome", "COMICSERIES_WHOLESOME"),
    ("BL (Boy Love)", "COMICSERIES_BL"),
    ("GL (Girl Love)", "COMICSERIES_GL"),
    ("LGBTQ+", "COMICSERIES_LGBTQ"),
    ("Thriller", "COMICSERIES_THRILLER"),
    ("Zombies", "COMICSERIES_ZOMBIES"),
    ("Post Apocalyptic", "COMICSERIES_POST_APOCALYPTIC"),
    ("School", "COMICSERIES_SCHOOL"),
    ("Sports", "COMICSERIES_SPORTS"),
    ("Animals", "COMICSERIES_ANIMALS"),
    ("Gaming", "COMICSERIES_GAMING"),
];

fn default_name() -> String {
    "Unknown".to_owned()
}

impl Comic {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let genre = self
            .genres
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter_map(|genre| genre_label(genre))
            .collect::<Vec<_>>()
            .join(", ");
        let author = self
            .creators
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter_map(|creator| creator.name.as_deref())
            .collect::<Vec<_>>()
            .join(", ");
        let thumbnail = self.cover_image.as_ref().map_or_else(String::new, |cover| {
            let base = cover.base_url.as_deref().unwrap_or_default();
            let name = cover.cover_sm.as_deref().unwrap_or_default();
            if base.is_empty() || name.is_empty() {
                String::new()
            } else {
                format!("{base}{name}")
            }
        });
        SManga {
            url: self.url.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(thumbnail),
            author: (!author.trim().is_empty()).then_some(author),
            description: self.description.clone(),
            genre: Some(genre),
            status: STATUS_ONGOING,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl Story {
    #[must_use]
    pub(crate) fn image_url(&self) -> String {
        self.story_image.as_ref().map_or_else(
            || "nullnull".to_owned(),
            |image| {
                format!(
                    "{}{}",
                    image.base_url.as_deref().unwrap_or("null"),
                    image.story.as_deref().unwrap_or("null")
                )
            },
        )
    }
}

#[must_use]
pub(crate) fn genre_label(value: &str) -> Option<&'static str> {
    GENRE_PAIRS
        .iter()
        .find(|(_, key)| *key == value)
        .map(|(label, _)| *label)
}

#[must_use]
pub(crate) fn parse_date(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_instant_timestamps() {
        assert_eq!(parse_date("2026-12-02T21:25:44.504Z"), 1_796_246_744_504);
    }

    #[test]
    fn unparsed_timestamps_are_zero() {
        assert_eq!(parse_date("2026-12-02"), 0);
    }

    #[test]
    fn unknown_genres_are_dropped() {
        assert_eq!(genre_label("COMICSERIES_DRAMA"), Some("Drama"));
        assert_eq!(genre_label("UNKNOWN"), None);
    }
}
