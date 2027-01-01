use std::collections::{HashMap, HashSet};

use ext_common::api::SourceError;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

type Models = HashMap<String, Value>;
type Chunks = HashMap<String, String>;

pub(crate) fn extract<T, F>(content_type: &str, body: &[u8], predicate: F) -> Result<T, SourceError>
where
    T: DeserializeOwned,
    F: Fn(&Value) -> bool + Copy,
{
    extract_optional(content_type, body, predicate)?.ok_or_else(missing_payload)
}

pub(crate) fn extract_optional<T, F>(
    content_type: &str,
    body: &[u8],
    predicate: F,
) -> Result<Option<T>, SourceError>
where
    T: DeserializeOwned,
    F: Fn(&Value) -> bool + Copy,
{
    let text = String::from_utf8_lossy(body);
    if content_type.contains("text/x-component") {
        return Ok(Flight::parse(&text).extract(predicate));
    }
    if content_type.contains("text/html") {
        let doc = Html::parse_document(&text);
        let stream = app_router_stream(&doc)?;
        let stream = String::from_utf8_lossy(&stream);
        let flight = Flight::parse(&stream);
        return Ok(if flight.payloads.is_empty() {
            pages_router_payload(&doc, predicate)?
        } else {
            flight.extract(predicate)
        });
    }
    Err(SourceError::Other(format!(
        "java.lang.IllegalStateException: Unsupported Content-Type for Next.js extraction: {content_type}"
    )))
}

#[must_use]
pub(crate) fn missing_payload() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

pub(crate) struct Flight {
    chunks: Chunks,
    models: Models,
    payloads: Vec<Value>,
}

impl Flight {
    #[must_use]
    pub(crate) fn parse(body: &str) -> Self {
        let mut chunks = Chunks::new();
        let mut models = Models::new();
        let payloads = parse_chunks(body, &mut chunks, &mut models);
        Self {
            chunks,
            models,
            payloads,
        }
    }

    pub(crate) fn extract<T, F>(&self, predicate: F) -> Option<T>
    where
        T: DeserializeOwned,
        F: Fn(&Value) -> bool + Copy,
    {
        for payload in &self.payloads {
            let resolved = resolve(payload, &self.chunks, &self.models, &HashSet::new());
            if let Some(found) = find_matching(&resolved, predicate) {
                return serde_json::from_value(found.clone()).ok();
            }
        }
        None
    }
}

fn find_matching<F>(value: &Value, predicate: F) -> Option<&Value>
where
    F: Fn(&Value) -> bool + Copy,
{
    match value {
        Value::Object(_) | Value::Array(_) if predicate(value) => Some(value),
        Value::Object(map) => map
            .values()
            .find_map(|child| find_matching(child, predicate)),
        Value::Array(items) => items
            .iter()
            .find_map(|child| find_matching(child, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn pages_router_payload<T, F>(doc: &Html, predicate: F) -> Result<Option<T>, SourceError>
where
    T: DeserializeOwned,
    F: Fn(&Value) -> bool + Copy,
{
    let selector = Selector::parse("script#__NEXT_DATA__")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let Some(script) = doc.select(&selector).next() else {
        return Ok(None);
    };
    let Ok(data) = serde_json::from_str::<Value>(&script.text().collect::<String>()) else {
        return Ok(None);
    };
    Ok(data
        .pointer("/props/pageProps")
        .and_then(|props| find_matching(props, predicate))
        .or_else(|| find_matching(&data, predicate))
        .and_then(|value| serde_json::from_value(value.clone()).ok()))
}

fn app_router_stream(doc: &Html) -> Result<Vec<u8>, SourceError> {
    let selector = Selector::parse("script:not([src])")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut stream = Vec::new();
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        if let Some(payload) = push_payload(&data) {
            stream.extend(payload);
        }
    }
    Ok(stream)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bits = 0_u32;
    let mut count = 0;
    for c in input.bytes().take_while(|c| *c != b'=') {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 255).ok()?);
            bits &= (1 << count) - 1;
        }
    }
    (count != 6 && bits == 0).then_some(out)
}

fn push_payload(data: &str) -> Option<Vec<u8>> {
    let (_, rest) = data.split_once("self.__next_f.push(")?;
    let raw = rest
        .trim_end()
        .trim_end_matches(';')
        .trim_end()
        .strip_suffix(')')?;
    let push: Value = serde_json::from_str(raw).ok()?;
    let array = push.as_array()?;
    let kind = array.first()?.as_i64()?;
    let content = array.get(1)?.as_str()?;
    match kind {
        1 => Some(content.as_bytes().to_vec()),
        3 => decode_base64(content),
        _ => None,
    }
}

fn parse_chunks(body: &str, chunks: &mut Chunks, models: &mut Models) -> Vec<Value> {
    let bytes = body.as_bytes();
    let mut results = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        let Some(offset) = bytes
            .get(position..)
            .and_then(|rest| rest.iter().position(|byte| *byte == b':'))
        else {
            break;
        };
        let colon = position + offset;
        let Some(id) = body
            .get(position..colon)
            .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        else {
            position += 1;
            continue;
        };
        position = colon + 1;
        if position >= bytes.len() {
            break;
        }
        if bytes.get(position) == Some(&b'T') {
            position += 1;
            let Some(offset) = bytes
                .get(position..)
                .and_then(|rest| rest.iter().position(|byte| *byte == b','))
            else {
                break;
            };
            let comma = position + offset;
            let Ok(length) = usize::from_str_radix(&body[position..comma], 16) else {
                break;
            };
            let start = comma + 1;
            let end = start.saturating_add(length).min(bytes.len());
            let content = body.get(start..end).unwrap_or_default();
            chunks.insert(id.to_owned(), content.to_owned());
            if let Ok(value) = serde_json::from_str::<Value>(content) {
                results.push(value);
            }
            position = start.max(end);
        } else {
            let (element, end) = parse_json_at(body, position);
            if let Some(element) = element {
                models.insert(id.to_owned(), element.clone());
                results.push(element);
            }
            position = end;
        }
    }
    results
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    let bytes = body.as_bytes();
    if start >= bytes.len() {
        return (None, start);
    }
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escape = false;
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        index += 1;
        if escape {
            escape = false;
            continue;
        }
        if byte == b'\\' && in_string {
            escape = true;
            continue;
        }
        if byte == b'"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        match byte {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    let text = body.get(start..index).unwrap_or_default();
                    return (serde_json::from_str(text).ok(), index);
                }
            }
            _ => {}
        }
        if depth == 0 && byte.is_ascii_whitespace() {
            let text = body.get(start..index.saturating_sub(1)).unwrap_or_default();
            return (serde_json::from_str(text).ok(), index);
        }
    }
    (None, index)
}

fn resolve(value: &Value, chunks: &Chunks, models: &Models, resolving: &HashSet<String>) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, child)| (key.clone(), resolve(child, chunks, models, resolving)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|child| resolve(child, chunks, models, resolving))
                .collect(),
        ),
        Value::String(text) => {
            resolve_string(text, chunks, models, resolving).unwrap_or_else(|| value.clone())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
    }
}

fn resolve_string(
    text: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if !text.starts_with('$') || text.len() < 2 {
        return None;
    }
    let rest = text.get(1..)?;
    let marker = rest.chars().next()?;
    match text {
        "$undefined" => return Some(Value::Null),
        "$Infinity" | "$-Infinity" | "$NaN" | "$-0" => return Some(Value::String(rest.to_owned())),
        _ => {}
    }
    match marker {
        '$' => Some(Value::String(rest.to_owned())),
        'D' | 'n' => Some(Value::String(rest.get(1..).unwrap_or_default().to_owned())),
        'Q' => resolve_map(rest.get(1..).unwrap_or_default(), chunks, models, resolving),
        'W' => resolve_set(rest.get(1..).unwrap_or_default(), chunks, models, resolving),
        'L' | '@' => resolve_model(rest.get(1..).unwrap_or_default(), chunks, models, resolving),
        _ => resolve_model(rest, chunks, models, resolving),
    }
}

fn resolve_model(
    reference: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    let segments: Vec<&str> = reference.split(':').collect();
    let id = *segments.first()?;
    if segments.len() == 1
        && let Some(chunk) = chunks.get(id)
    {
        return Some(Value::String(chunk.clone()));
    }
    if resolving.contains(id) {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let mut value = models.get(id)?.clone();
    for segment in segments.iter().skip(1) {
        if let Value::String(text) = &value
            && text.starts_with('$')
        {
            value = resolve_string(text, chunks, models, &guard)?;
        }
        value = walk_segment(&value, segment)?;
    }
    Some(resolve(&value, chunks, models, &guard))
}

fn walk_segment(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) => {
            let is_element = items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$");
            if is_element {
                match segment {
                    "type" => items.get(1).cloned(),
                    "key" => items.get(2).cloned(),
                    "props" => items.get(3).cloned(),
                    _ => segment
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| items.get(index).cloned()),
                }
            } else {
                segment
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get(index).cloned())
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn resolve_map(
    id: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let entries = models.get(id)?.clone();
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let resolved = resolve(&entries, chunks, models, &guard);
    let mut map = Map::new();
    for entry in resolved.as_array()? {
        let pair = entry.as_array()?;
        if pair.len() != 2 {
            continue;
        }
        let key = match pair.first() {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => continue,
        };
        if let Some(value) = pair.get(1) {
            map.insert(key, value.clone());
        }
    }
    Some(Value::Object(map))
}

fn resolve_set(
    id: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let values = models.get(id)?.clone();
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    Some(resolve(&values, chunks, models, &guard))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_flight_resolves_byte_chunks_and_outlined_paths() {
        let flight = Flight::parse(concat!(
            "1:[\"$\",\"div\",null,{\"story\":\"$2:title\"}]\n",
            "2:{\"title\":\"$3\"}\n",
            "3:T4,çay",
        ));
        let found: Value = flight
            .extract(|value| value.get("story").is_some())
            .unwrap();
        assert_eq!(*found.get("story").unwrap(), "çay");
    }

    #[test]
    fn html_flight_joins_pushes_before_parsing() {
        let html = br#"<script>self.__next_f.push([1,"1:{\"story\":"])</script>
                       <script>self.__next_f.push([1,"\"News\"}\n"])</script>"#;
        let found: Value =
            extract("text/html", html, |value| value.get("story").is_some()).unwrap();
        assert_eq!(*found.get("story").unwrap(), "News");
    }
}
#[cfg(test)]
mod base64_tests {
    use super::decode_base64;

    #[test]
    fn decodes_stream_payloads() {
        assert_eq!(decode_base64("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(decode_base64("!"), None);
    }
}
