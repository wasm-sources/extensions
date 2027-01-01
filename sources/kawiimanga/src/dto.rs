use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::crypto::MarkdownDescription;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaList {
    pub results: Vec<Manga>,
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manga {
    pub slug: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    cover_url: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    title_ar: Option<String>,
    #[serde(default)]
    alt_titles: Vec<String>,
    #[serde(default)]
    rating: Option<f64>,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    id: String,
    title: String,
    number: f64,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Token {
    pub token: String,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

#[derive(Deserialize)]
pub(crate) struct PagesBox {
    #[serde(rename = "box")]
    pub box_field: BoxField,
}

#[derive(Deserialize)]
pub(crate) struct BoxField {
    pub i: String,
    pub d: String,
}

#[derive(Deserialize)]
pub(crate) struct Pages {
    pub pages: Vec<String>,
}

fn valid(value: Option<&String>) -> Option<String> {
    value
        .map(String::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("unknown"))
        .map(str::to_owned)
}

fn parse_instant(value: Option<&String>) -> i64 {
    let Some(text) = value else {
        return 0;
    };
    DateTime::parse_from_rfc3339(text).map_or(0, |datetime| datetime.timestamp_millis())
}

fn number_text(number: f64) -> String {
    number.to_string()
}

impl Manga {
    fn status(&self) -> i32 {
        match self.status.as_deref() {
            Some("ongoing") => 1,
            Some("coming_soon") => 8,
            Some("completed") => 2,
            Some("cancelled") => 5,
            Some("dropped") => 7,
            _ => 0,
        }
    }

    fn genres(&self) -> String {
        let mut genres: Vec<String> = Vec::new();
        match self.kind.as_deref() {
            Some("manga") => genres.push("Manga".to_owned()),
            Some("manhua") => genres.push("Manhua".to_owned()),
            Some("manhwa") => genres.push("Manhwa".to_owned()),
            _ => {}
        }
        for genre in &self.genres {
            if !genres.contains(genre) {
                genres.push(genre.clone());
            }
        }
        genres.join(", ")
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        let mut description = MarkdownDescription::default();
        description.rating(self.rating.filter(|rating| *rating > 0.0), 5.0, None);
        description.description(self.description.as_deref());
        let mut titles: Vec<String> = Vec::new();
        if let Some(title_ar) = &self.title_ar {
            titles.push(title_ar.clone());
        }
        titles.extend(self.alt_titles.iter().cloned());
        let lowered = self.title.to_lowercase();
        titles.retain(|title| title.to_lowercase() != lowered);
        description.alt_titles(&titles, "Alternative Names");

        SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.cover_url.clone(),
            author: valid(self.author.as_ref()),
            artist: valid(self.artist.as_ref()),
            description: description.build(),
            genre: Some(self.genres()),
            status: self.status(),
            rating: self
                .rating
                .filter(|rating| *rating > 0.0)
                .and_then(|rating| ext_common::metadata::rating_from_scale(rating, 5.0, None)),
            alt_titles: titles,
            original_language: self
                .kind
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            initialized: true,
            ..SManga::default()
        }
    }

    pub(crate) fn to_schapters(&self) -> Vec<SChapter> {
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&self.slug))
            .collect()
    }
}

impl Chapter {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let number = number_text(self.number);
        let base_name = format!("الفصل {number}");
        let name = if self.title == base_name {
            base_name
        } else {
            format!("{base_name} - {}", self.title)
        };
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.clone()));
        SChapter {
            url: format!("{slug}/{number}"),
            name,
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32"
            )]
            chapter_number: self.number as f32,
            number: Some(ext_common::metadata::chapter_number_string(self.number)),
            scanlator: None,
            date_upload: parse_instant(self.created_at.as_ref()),
            memo,
            ..Default::default()
        }
    }
}
