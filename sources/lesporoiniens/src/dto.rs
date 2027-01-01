use ext_common::api::{SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(crate) struct ConfigResponse {
    #[serde(rename = "LOCAL_SERIES_FILES")]
    pub local_series_files: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesData {
    pub title: String,
    pub description: Option<String>,
    pub artist: Option<String>,
    pub author: Option<String>,
    pub cover: Option<String>,
    pub tags: Option<Vec<String>>,
    #[serde(rename = "release_status")]
    pub release_status: Option<String>,
    #[serde(rename = "alternative_titles")]
    pub alternative_titles: Option<Vec<String>>,
    pub chapters: Option<Value>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    pub title: Option<String>,
    pub volume: Option<String>,
    #[serde(rename = "last_updated", default, deserialize_with = "safe_long")]
    pub last_updated: i64,
    #[serde(default)]
    pub licencied: bool,
    pub groups: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
pub(crate) struct LocalReaderData {
    pub series: LocalSeriesData,
}

#[derive(Deserialize)]
pub(crate) struct LocalSeriesData {
    pub chapters: Option<Value>,
}

#[derive(Deserialize)]
pub(crate) struct PageData {
    pub link: String,
}

fn safe_long<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::Number(number) => number.as_i64().unwrap_or(0),
        Value::String(text) => text.parse::<i64>().unwrap_or(0),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => 0,
    })
}

pub(crate) fn chapter_map(
    value: Option<&Value>,
) -> Result<Vec<(String, ChapterData)>, serde_json::Error> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    match value {
        Value::Object(entries) => entries
            .iter()
            .map(|(key, entry)| Ok((key.clone(), serde_json::from_value(entry.clone())?)))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                Ok((
                    (index + 1).to_string(),
                    serde_json::from_value(item.clone())?,
                ))
            })
            .collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Ok(Vec::new()),
    }
}

pub(crate) fn manga_url(series: &SeriesData) -> String {
    format!("/{}", to_slug(Some(&series.title)))
}

pub(crate) fn to_smanga(series: &SeriesData) -> SManga {
    SManga {
        url: manga_url(series),
        title: Some(series.title.clone()),
        thumbnail_url: series.cover.clone(),
        author: series.author.clone(),
        artist: series.artist.clone(),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..SManga::default()
    }
}

pub(crate) fn to_detailed_smanga(series: &SeriesData) -> SManga {
    let base_description = series
        .description
        .clone()
        .filter(|text| !text.to_lowercase().contains("pas de synopsis"));
    let alternative_titles = series.alternative_titles.clone();
    let description = match &alternative_titles {
        Some(titles) if !titles.is_empty() => {
            let mut out = String::new();
            if let Some(base) = base_description
                .as_ref()
                .filter(|text| !text.trim().is_empty())
            {
                out.push_str(base);
                out.push_str("\n\n");
            }
            out.push_str("Alternative Titles:\n");
            out.push_str(
                &titles
                    .iter()
                    .map(|title| format!("• {title}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            Some(out)
        }
        _ => base_description,
    };
    SManga {
        genre: Some(series.tags.clone().unwrap_or_default().join(", ")),
        status: match series.release_status.as_deref() {
            Some("En cours") => 1,
            Some("Finis" | "Fini") => 2,
            _ => 0,
        },
        description,
        ..to_smanga(series)
    }
}

pub(crate) fn to_slug(input: Option<&str>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    let mut out = String::with_capacity(input.len());
    for character in input.to_lowercase().chars() {
        let mapped = unaccent(character);
        if mapped.is_ascii_lowercase() || mapped.is_ascii_digit() || mapped == '-' {
            out.push(mapped);
        } else if is_java_space(mapped) {
            out.push('-');
        }
    }
    out
}

const fn is_java_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

const fn unaccent(character: char) -> char {
    match character {
        'à' | 'á' | 'â' | 'ä' | 'ã' => 'a',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_strip_accents_and_punctuation() {
        assert_eq!(to_slug(Some("Jour Après Jour")), "jour-apres-jour");
        assert_eq!(
            to_slug(Some("L'amour à sens unique de Momoi")),
            "lamour-a-sens-unique-de-momoi"
        );
        assert_eq!(to_slug(Some("Ça & Là !")), "ca--la-");
        assert_eq!(to_slug(None), "");
    }

    #[test]
    fn chapter_maps_accept_objects_and_arrays() {
        let object: Value =
            serde_json::from_str(r#"{"1":{"title":"A"},"2":{"title":"B"}}"#).unwrap();
        let map = chapter_map(Some(&object)).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(1).unwrap().1.title.as_deref(), Some("B"));

        let array: Value = serde_json::from_str(r#"[{"title":"A"},{"title":"B"}]"#).unwrap();
        let map = chapter_map(Some(&array)).unwrap();
        assert_eq!(map.first().unwrap().1.title.as_deref(), Some("A"));
        assert_eq!(map.get(1).unwrap().1.title.as_deref(), Some("B"));

        assert!(chapter_map(None).unwrap().is_empty());
    }

    #[test]
    fn last_updated_accepts_numbers_and_dates() {
        let chapter: ChapterData =
            serde_json::from_str(r#"{"title":"A","last_updated":1723845600}"#).unwrap();
        assert_eq!(chapter.last_updated, 1_723_845_600);
        let chapter: ChapterData =
            serde_json::from_str(r#"{"title":"A","last_updated":"11/10/2026/00h18"}"#).unwrap();
        assert_eq!(chapter.last_updated, 0);
        let chapter: ChapterData = serde_json::from_str(r#"{"title":"A"}"#).unwrap();
        assert_eq!(chapter.last_updated, 0);
    }
}
