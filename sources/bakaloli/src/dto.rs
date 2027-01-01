use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const UNKNOWN_CHAPTER_NUMBER: f32 = -1.0;

static NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?").ok());

#[derive(Serialize)]
pub(crate) struct ListRequest<'a> {
    action: &'static str,
    items: ListItems<'a>,
}

impl<'a> ListRequest<'a> {
    #[must_use]
    pub(crate) fn get(href: &'a str) -> Self {
        Self {
            action: "get",
            items: ListItems { href, what: 1 },
        }
    }
}

#[derive(Serialize)]
struct ListItems<'a> {
    href: &'a str,
    what: i32,
}

#[derive(Deserialize)]
pub(crate) struct ListDto {
    pub items: Vec<ItemDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ItemDto {
    pub href: String,
    pub last_modified: i64,
    pub time: i64,
    #[serde(default)]
    pub thumb_square: Option<String>,
    #[serde(default)]
    pub tags: Option<TagsDto>,
}

#[derive(Deserialize)]
pub(crate) struct TagsDto {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub author: Option<Value>,
    #[serde(default)]
    pub artist: Option<Value>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

impl ItemDto {
    #[must_use]
    pub(crate) fn is_folder(&self) -> bool {
        self.href.ends_with('/')
    }

    pub(crate) fn name(&self, base_url: &str) -> Result<String, SourceError> {
        let url = Url::parse(&format!("{base_url}{}", self.href))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let last = url
            .path_segments()
            .and_then(|segments| segments.rev().find(|segment| !segment.is_empty()))
            .ok_or_else(|| SourceError::Other(format!("no name in {}", self.href)))?;
        Ok(percent_decode_str(last).decode_utf8_lossy().into_owned())
    }

    pub(crate) fn number(&self, base_url: &str) -> Result<Option<f32>, SourceError> {
        let name = self.name(base_url)?;
        Ok(NUMBER_RE
            .as_ref()
            .and_then(|re| re.find(&name))
            .and_then(|found| found.as_str().parse::<f32>().ok()))
    }

    pub(crate) fn to_smanga(&self, base_url: &str) -> Result<SManga, SourceError> {
        let tags = self.tags.as_ref();
        Ok(SManga {
            url: self.href.clone(),
            title: Some(self.name(base_url)?),
            thumbnail_url: self
                .thumb_square
                .as_ref()
                .map(|thumb| format!("{base_url}{thumb}")),
            author: tags
                .and_then(|tags| tags.author.as_ref())
                .map(names)
                .transpose()?,
            artist: tags
                .and_then(|tags| tags.artist.as_ref())
                .map(names)
                .transpose()?,
            description: tags
                .and_then(|tags| tags.description.clone())
                .filter(|description| !description.trim().is_empty()),
            genre: tags.and_then(|tags| tags.kind.clone()),
            status: status_code(tags.and_then(|tags| tags.status.as_deref())),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        })
    }

    pub(crate) fn to_schapter(&self, base_url: &str) -> Result<SChapter, SourceError> {
        Ok(SChapter {
            url: self.href.clone(),
            name: self.name(base_url)?,
            chapter_number: self.number(base_url)?.unwrap_or(UNKNOWN_CHAPTER_NUMBER),
            scanlator: None,
            date_upload: self.time,
            memo: Map::new(),
            ..Default::default()
        })
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => STATUS_ONGOING,
        Some("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    }
}

fn names(value: &Value) -> Result<String, SourceError> {
    match value {
        Value::Array(items) => Ok(items
            .iter()
            .map(primitive_text)
            .collect::<Result<Vec<_>, _>>()?
            .join(", ")),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => primitive_text(other),
    }
}

fn primitive_text(value: &Value) -> Result<String, SourceError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null => Ok("null".to_owned()),
        Value::Array(_) | Value::Object(_) => {
            Err(SourceError::Other("expected a JSON primitive".to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(href: &str) -> ItemDto {
        ItemDto {
            href: href.to_owned(),
            last_modified: 0,
            time: 0,
            thumb_square: None,
            tags: None,
        }
    }

    #[test]
    fn name_is_the_last_decoded_segment() {
        let base = "https://bakaloli.eu";
        assert_eq!(item("/My%20Series/").name(base).expect("name"), "My Series");
        assert_eq!(
            item("/Series/Ch 1.5.png").name(base).expect("name"),
            "Ch 1.5.png"
        );
    }

    #[test]
    fn chapter_number_is_the_first_decimal_in_the_name() {
        let base = "https://bakaloli.eu";
        assert_eq!(
            item("/S/Chapter 12.5/").number(base).expect("number"),
            Some(12.5)
        );
        assert_eq!(item("/S/Oneshot/").number(base).expect("number"), None);
    }

    #[test]
    fn author_lists_are_joined() {
        let single = Value::String("A".to_owned());
        let many = serde_json::json!(["A", "B"]);
        assert_eq!(names(&single).expect("single"), "A");
        assert_eq!(names(&many).expect("many"), "A, B");
    }
}
