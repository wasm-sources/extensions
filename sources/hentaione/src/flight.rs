use std::collections::HashMap;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ext_common::api::{Page, SourceError};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Value;

const PUSH: &str = "self.__next_f.push(";
const REF_DEPTH: usize = 64;

#[derive(Deserialize)]
struct Slide {
    src: String,
}

pub(crate) fn document_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let mut stream = Vec::new();
    let selector = Selector::parse("script:not([src])")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    for script in doc.select(&selector) {
        let data = script.text().collect::<String>();
        if let Some((_, push)) = data.split_once(PUSH)
            && let Some(push) = push
                .trim_end()
                .trim_end_matches(';')
                .trim_end()
                .strip_suffix(')')
            && let Ok((kind, content)) = serde_json::from_str::<(u8, String)>(push)
        {
            match kind {
                1 => stream.extend_from_slice(content.as_bytes()),
                3 => {
                    if let Ok(bytes) = STANDARD.decode(&content) {
                        stream.extend(bytes);
                    }
                }
                _ => {}
            }
        }
    }
    let stream = String::from_utf8_lossy(&stream);
    let rows = read_rows(&stream);
    if !rows.is_empty() {
        return pages_from_rows(&rows);
    }

    let selector = Selector::parse("script#__NEXT_DATA__")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let root = doc
        .select(&selector)
        .next()
        .and_then(|script| serde_json::from_str::<Value>(&script.text().collect::<String>()).ok())
        .ok_or_else(missing_slides)?;
    let empty = HashMap::new();
    let slides = root
        .pointer("/props/pageProps")
        .and_then(find_slides)
        .or_else(|| find_slides(&root))
        .ok_or_else(missing_slides)?;
    make_pages(resolve(slides, &empty, 0))
}

pub(crate) fn stream_pages(stream: &str) -> Result<Vec<Page>, SourceError> {
    pages_from_rows(&read_rows(stream))
}

struct Row<'a> {
    id: &'a str,
    model: Value,
    text: Option<&'a str>,
}

fn read_rows(mut stream: &str) -> Vec<Row<'_>> {
    let mut rows = Vec::new();
    while let Some((id, payload)) = stream.split_once(':') {
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            let Some((_, rest)) = stream.split_once('\n') else {
                break;
            };
            stream = rest;
            continue;
        }
        if let Some(text) = payload.strip_prefix('T') {
            let Some((length, contents)) = text.split_once(',') else {
                break;
            };
            let Ok(length) = usize::from_str_radix(length, 16) else {
                break;
            };
            let (Some(text), Some(rest)) = (contents.get(..length), contents.get(length..)) else {
                break;
            };
            let model =
                serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
            rows.push(Row {
                id,
                model,
                text: Some(text),
            });
            stream = rest.strip_prefix('\n').unwrap_or(rest);
        } else {
            let (line, rest) = payload.split_once('\n').unwrap_or((payload, ""));
            if let Ok(model) = serde_json::from_str(line) {
                rows.push(Row {
                    id,
                    model,
                    text: None,
                });
            }
            stream = rest;
        }
    }
    rows
}

fn pages_from_rows(rows: &[Row<'_>]) -> Result<Vec<Page>, SourceError> {
    let models = rows
        .iter()
        .map(|row| (row.id, row))
        .collect::<HashMap<_, _>>();
    let slides = rows
        .iter()
        .find_map(|row| find_slides(&row.model))
        .ok_or_else(missing_slides)?;
    make_pages(resolve(slides, &models, 0))
}

fn find_slides(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(fields) => fields
            .get("slides")
            .or_else(|| fields.values().find_map(find_slides)),
        Value::Array(values) => values.iter().find_map(find_slides),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn resolve(value: &Value, rows: &HashMap<&str, &Row<'_>>, depth: usize) -> Value {
    if depth >= REF_DEPTH {
        return value.clone();
    }
    match value {
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|item| resolve(item, rows, depth + 1))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), resolve(value, rows, depth + 1)))
                .collect(),
        ),
        Value::String(value) => {
            resolve_string(value, rows, depth).unwrap_or_else(|| Value::String(value.clone()))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
    }
}

fn resolve_string(value: &str, rows: &HashMap<&str, &Row<'_>>, depth: usize) -> Option<Value> {
    let reference = value.strip_prefix('$')?;
    if reference.starts_with(['$', 'D', 'n']) {
        let literal = if reference.starts_with('$') {
            reference
        } else {
            reference.get(1..)?
        };
        return Some(Value::String(literal.to_owned()));
    }
    let reference = reference.strip_prefix(['L', '@', 'W']).unwrap_or(reference);
    let mut segments = reference.split(':');
    let row = rows.get(segments.next()?)?;
    let Some(segment) = segments.next() else {
        return Some(if let Some(text) = row.text {
            Value::String(text.to_owned())
        } else {
            resolve(&row.model, rows, depth + 1)
        });
    };
    let mut target = &row.model;
    for segment in std::iter::once(segment).chain(segments) {
        target = match target {
            Value::Array(items) => {
                let index = match (items.first().and_then(Value::as_str), segment) {
                    (Some("$"), "type") => 1,
                    (Some("$"), "key") => 2,
                    (Some("$"), "props") => 3,
                    _ => segment.parse().ok()?,
                };
                items.get(index)?
            }
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_) => target.get(segment)?,
        };
    }
    Some(resolve(target, rows, depth + 1))
}

fn make_pages(slides: Value) -> Result<Vec<Page>, SourceError> {
    let slides: Vec<Slide> =
        serde_json::from_value(slides).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(slides
        .into_iter()
        .enumerate()
        .map(|(index, slide)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(slide.src),
            music_key: None,
        })
        .collect())
}

fn missing_slides() -> SourceError {
    SourceError::Other("missing viewer slides".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_split_flight_pushes_and_resolves_text_rows() {
        let doc = Html::parse_document(concat!(
            r#"<script>self.__next_f.push([1,"1:{\"slid"])</script>"#,
            r#"<script>self.__next_f.push([1,"es\":[{\"src\":\"$2\"}]}\n2:T5,café"])</script>"#,
        ));
        let pages = document_pages(&doc).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages.first().unwrap().image_url.as_deref(), Some("café"));
    }

    #[test]
    fn requires_every_slide_to_have_an_image() {
        assert!(stream_pages("1:{\"slides\":[{}]}\n").is_err());
    }
}
