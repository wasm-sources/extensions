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
    F: Fn(&Map<String, Value>) -> bool + Copy,
{
    let text = String::from_utf8_lossy(body);
    if content_type.contains("text/x-component") {
        return extract_rsc(&text, predicate);
    }
    if content_type.contains("text/html") {
        let stream = app_router_stream(&text)?;
        return extract_rsc(&stream, predicate);
    }
    Err(SourceError::Other(format!(
        "unsupported content type for a Next.js payload: {content_type}"
    )))
}

fn extract_rsc<T, F>(body: &str, predicate: F) -> Result<T, SourceError>
where
    T: DeserializeOwned,
    F: Fn(&Map<String, Value>) -> bool + Copy,
{
    let mut chunks = Chunks::new();
    let mut models = Models::new();
    let payloads = parse_chunks(body, &mut chunks, &mut models);
    for payload in payloads {
        let resolved = resolve(&payload, &chunks, &models, &HashSet::new());
        if let Some(found) = find_matching(&resolved, predicate) {
            return serde_json::from_value(found.clone())
                .map_err(|error| SourceError::Other(format!("next.js payload: {error}")));
        }
    }
    Err(SourceError::Other(
        "no matching Next.js payload in the response".to_owned(),
    ))
}

fn find_matching<F>(value: &Value, predicate: F) -> Option<&Value>
where
    F: Fn(&Map<String, Value>) -> bool + Copy,
{
    match value {
        Value::Object(map) => {
            if predicate(map) {
                return Some(value);
            }
            map.values()
                .find_map(|child| find_matching(child, predicate))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|child| find_matching(child, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn app_router_stream(body: &str) -> Result<String, SourceError> {
    let doc = Html::parse_document(body);
    let selector = Selector::parse("script:not([src])")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut stream = String::new();
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(payload) = push_payload(&data) else {
            continue;
        };
        stream.push_str(&payload);
    }
    Ok(stream)
}

fn push_payload(data: &str) -> Option<String> {
    let start = data.find("self.__next_f.push(")? + "self.__next_f.push(".len();
    let rest = data.get(start..)?;
    let end = rest.rfind(']')?;
    let raw = rest.get(..=end)?;
    let push: Value = serde_json::from_str(raw).ok()?;
    let array = push.as_array()?;
    let kind = array.first()?.as_i64()?;
    let content = array.get(1)?.as_str()?;
    match kind {
        1 => Some(content.to_owned()),
        3 => decode_base64(content),
        _ => None,
    }
}

fn decode_base64(input: &str) -> Option<String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(input)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(input))
        .ok()?;
    String::from_utf8(bytes).ok()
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
        let id = &body[position..colon];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            position += 1;
            continue;
        }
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
        '$' | 'D' | 'n' => Some(Value::String(rest.get(1..).unwrap_or_default().to_owned())),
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

    #[derive(serde::Deserialize)]
    struct Row {
        title: String,
        total: i32,
    }

    fn has_row(map: &Map<String, Value>) -> bool {
        map.contains_key("title") && map.contains_key("total")
    }

    #[test]
    fn extracts_a_matching_row_from_the_flight_stream() -> Result<(), SourceError> {
        let body = concat!(
            "1:\"$Sreact.fragment\"\n",
            "2:[\"$\",\"div\",null,{\"payload\":{\"title\":\"All or nothing\",\"total\":3}}]\n",
            "3:T5,{\"title\":\"chunk\",\"total\":4}\n",
        );
        let row: Row = extract("text/x-component", body.as_bytes(), has_row)?;
        assert_eq!(row.title, "All or nothing");
        assert_eq!(row.total, 3);
        Ok(())
    }

    #[test]
    fn resolves_model_references() -> Result<(), SourceError> {
        let body = concat!(
            "5:{\"title\":\"referenced\",\"total\":7}\n",
            "6:{\"payload\":\"$5\"}\n",
        );
        let row: Row = extract("text/x-component", body.as_bytes(), has_row)?;
        assert_eq!(row.title, "referenced");
        assert_eq!(row.total, 7);
        Ok(())
    }

    #[test]
    fn rejects_a_payload_without_a_match() {
        let body = "1:\"$Sreact.fragment\"\n";
        let result: Result<Row, SourceError> =
            extract("text/x-component", body.as_bytes(), has_row);
        assert!(result.is_err());
    }

    #[test]
    fn resolves_date_and_undefined_markers() {
        let chunks = Chunks::new();
        let models = Models::new();
        let guard = HashSet::new();
        assert_eq!(
            resolve_string("$D2026-12-05T18:28:08.237Z", &chunks, &models, &guard),
            Some(Value::String("2026-12-05T18:28:08.237Z".to_owned()))
        );
        assert_eq!(
            resolve_string("$undefined", &chunks, &models, &guard),
            Some(Value::Null)
        );
        assert_eq!(
            resolve_string("$$escaped", &chunks, &models, &guard),
            Some(Value::String("escaped".to_owned()))
        );
        assert_eq!(resolve_string("plain", &chunks, &models, &guard), None);
    }
}
