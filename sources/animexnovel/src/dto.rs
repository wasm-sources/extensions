use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_PUBLISHING_FINISHED: i32 = 4;

const SUPPORTED_TYPES: &[&str] = &["Mangá", "Manhwa", "Manhua"];

static TITLE_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)\(({})\)", SUPPORTED_TYPES.join("|"))).ok());

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    pub name: Value,
    #[serde(rename = "alternateName")]
    pub alternate_name: Value,
    pub author: Option<Value>,
    pub illustrator: Option<Value>,
    pub genre: Value,
    pub description: Option<String>,
    #[serde(rename = "creativeWorkStatus")]
    pub creative_work_status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub title: String,
    pub id: i64,
    pub link: String,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let title = match &self.name {
            Value::Array(items) => items.first().map_or_else(|| "null".to_owned(), json_string),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)) => json_string(other),
        };
        let alternate = match &self.alternate_name {
            Value::Array(items) => items.iter().map(json_string).collect::<Vec<_>>().join(", "),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)) => json_string(other),
        };
        let genre = match &self.genre {
            Value::Array(items) => items.iter().map(json_string).collect::<Vec<_>>().join(", "),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)) => json_string(other),
        };
        let description = format!(
            "{}\n\n\nNomes Alternativos: {}\n",
            self.description.as_deref().unwrap_or("null"),
            title_clean_up(&alternate)
        );
        SManga {
            url: String::new(),
            title: Some(title_clean_up(&title)),
            artist: self.illustrator.as_ref().map(person_name),
            author: self.author.as_ref().map(person_name),
            description: Some(description),
            genre: Some(genre),
            status: status_code(self.creative_work_status.as_deref()),
            thumbnail_url: None,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        let name = self
            .title
            .split_once('–')
            .map_or(self.title.as_str(), |(_, rest)| rest)
            .trim()
            .to_owned();
        let mut memo = Map::new();
        memo.insert("link".to_owned(), Value::String(self.link.clone()));
        SChapter {
            url: self.id.to_string(),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo,
            ..Default::default()
        }
    }
}

fn json_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => String::new(),
    }
}

fn person_name(value: &Value) -> String {
    value.get("name").map_or_else(String::new, json_string)
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        Some("published") => STATUS_PUBLISHING_FINISHED,
        _ => STATUS_UNKNOWN,
    }
}

pub(crate) fn title_clean_up(title: &str) -> String {
    TITLE_SUFFIX
        .as_ref()
        .map_or_else(
            || title.to_owned(),
            |regex| regex.replace_all(title, "").into_owned(),
        )
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> MangaDto {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn title_clean_up_drops_the_type_suffix() {
        assert_eq!(title_clean_up("Solo Leveling (Manhwa) "), "Solo Leveling");
        assert_eq!(title_clean_up("Naruto (mangá)"), "Naruto");
        assert_eq!(title_clean_up("Plain Title"), "Plain Title");
    }

    #[test]
    fn manga_dto_maps_arrays_and_people() {
        let dto = parse(
            r#"{
                "name": ["The 100 Curses (Manhwa)", "As 100 Maldições"],
                "alternateName": ["Alt A", "Alt B"],
                "author": {"name": "Tinta"},
                "illustrator": {"name": "Seolbum Kim"},
                "genre": ["Drama", "Fantasy"],
                "description": "Desc",
                "creativeWorkStatus": "Completed"
            }"#,
        );
        let manga = dto.to_smanga();
        assert_eq!(manga.title.as_deref(), Some("The 100 Curses"));
        assert_eq!(manga.author.as_deref(), Some("Tinta"));
        assert_eq!(manga.artist.as_deref(), Some("Seolbum Kim"));
        assert_eq!(manga.genre.as_deref(), Some("Drama, Fantasy"));
        assert_eq!(manga.status, STATUS_COMPLETED);
        assert_eq!(
            manga.description.as_deref(),
            Some("Desc\n\n\nNomes Alternativos: Alt A, Alt B\n")
        );
        assert!(manga.initialized);
    }

    #[test]
    fn manga_dto_missing_optional_values_stay_null() {
        let dto = parse(
            r#"{"name": "Title", "alternateName": "Alt", "genre": "Drama",
                "creativeWorkStatus": "Ongoing"}"#,
        );
        let manga = dto.to_smanga();
        assert_eq!(manga.title.as_deref(), Some("Title"));
        assert_eq!(manga.author, None);
        assert_eq!(manga.artist, None);
        assert_eq!(manga.status, STATUS_ONGOING);
        assert_eq!(
            manga.description.as_deref(),
            Some("null\n\n\nNomes Alternativos: Alt\n")
        );
    }

    #[test]
    fn chapter_name_follows_the_last_dash() {
        let dto: ChapterDto =
            serde_json::from_str(r#"{"title":"Series – Capítulo 7","id":42,"link":"http://x/"}"#)
                .unwrap();
        let chapter = dto.to_schapter();
        assert_eq!(chapter.name, "Capítulo 7");
        assert_eq!(chapter.url, "42");
        assert_eq!(
            chapter.memo.get("link").and_then(Value::as_str),
            Some("http://x/")
        );
        let plain: ChapterDto =
            serde_json::from_str(r#"{"title":"Capítulo 1","id":1,"link":"l"}"#).unwrap();
        assert_eq!(plain.to_schapter().name, "Capítulo 1");
    }
}
