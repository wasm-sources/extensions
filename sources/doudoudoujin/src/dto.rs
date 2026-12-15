use chrono::DateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const UNKNOWN_CHAPTER_NUMBER: f32 = -1.0;

const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("ar", "العربية"),
    ("de", "Deutsch"),
    ("en", "English"),
    ("es", "español"),
    ("fr", "français"),
    ("hi", "हिन्दी"),
    ("id", "Bahasa Indonesia"),
    ("it", "italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("ms", "Bahasa Melayu"),
    ("nl", "Nederlands"),
    ("pl", "polski"),
    ("pt", "português"),
    ("ru", "русский"),
    ("th", "ไทย"),
    ("tr", "Türkçe"),
    ("uk", "українська"),
    ("vi", "Tiếng Việt"),
    ("zh", "中文"),
];

#[derive(Deserialize)]
pub struct SeriesListDto {
    pub series: SeriesPageDto,
}

#[derive(Deserialize)]
pub struct SeriesPageDto {
    pub items: Vec<SeriesDto>,
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesDto {
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub genres: Vec<GenreDto>,
}

#[derive(Deserialize)]
pub struct GenreDto {
    pub name: String,
}

#[derive(Deserialize)]
pub struct SeriesDetailsDto {
    pub series: SeriesDto,
    pub mangas: Vec<MangaDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MangaDto {
    pub title: String,
    pub slug: String,
    pub language: String,
    #[serde(default)]
    pub chapter_number: Option<f32>,
    #[serde(default)]
    pub publish_date: Option<String>,
}

#[derive(Deserialize)]
pub struct MangaPagesDto {
    pub manga: PagesDto,
}

#[derive(Deserialize)]
pub struct PagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageDto {
    pub page_number: i32,
    pub image_url: String,
}

impl SeriesDto {
    #[must_use]
    pub fn matches(&self, query: &str) -> bool {
        contains_ignore_case(&self.title, query)
            || self
                .author
                .as_deref()
                .is_some_and(|author| contains_ignore_case(author, query))
    }

    #[must_use]
    pub fn to_smanga(&self) -> SManga {
        let mut markdown = MarkdownDescription::default();
        if let Some(description) = &self.description {
            markdown.description_text(description);
        }
        let genres: Vec<&str> = self
            .genres
            .iter()
            .map(|genre| genre.name.as_str())
            .collect();
        SManga {
            url: format!("/series/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail_url.clone(),
            author: self.author.clone(),
            artist: None,
            description: markdown.build(),
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            status: status_code(self.status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
        }
    }
}

impl MangaDto {
    #[must_use]
    pub fn number(&self) -> f32 {
        self.chapter_number.unwrap_or(0.0)
    }

    #[must_use]
    pub fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("/mangas/{}", self.slug),
            name: self.title.clone(),
            chapter_number: self.chapter_number.unwrap_or(UNKNOWN_CHAPTER_NUMBER),
            scanlator: Some(language_label(&self.language)),
            date_upload: self
                .publish_date
                .as_deref()
                .and_then(parse_instant)
                .unwrap_or(0),
            memo: Map::new(),
        }
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_instant(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|instant| instant.timestamp_millis())
}

fn language_label(tag: &str) -> String {
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let name = LANGUAGE_NAMES
        .iter()
        .find(|(code, _)| *code == primary)
        .map_or(primary.as_str(), |(_, name)| name);
    capitalize_first(name)
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_labels_are_capitalized_native_names() {
        assert_eq!(language_label("pt-BR"), "Português");
        assert_eq!(language_label("en"), "English");
        assert_eq!(language_label("xx"), "Xx");
    }

    #[test]
    fn publish_dates_are_epoch_millis() {
        assert_eq!(parse_instant("1970-01-01T00:00:01.500Z"), Some(1500));
        assert_eq!(parse_instant("not a date"), None);
    }
}
