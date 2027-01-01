use std::collections::{HashMap, HashSet};

use scraper::{Html, Selector};
use serde_json::{Map, Value};

type Models = HashMap<String, Value>;
type Chunks = HashMap<String, String>;

const PUSH_MARKER: &str = "self.__next_f.push(";

pub(crate) struct Flight {
    rows: Vec<Value>,
}

impl Flight {
    #[must_use]
    pub(crate) fn from_document(doc: &Html) -> Self {
        let mut chunks = Chunks::new();
        let mut models = Models::new();
        let payloads = parse_chunks(&app_router_stream(doc), &mut chunks, &mut models);
        let rows = payloads
            .iter()
            .map(|payload| resolve(payload, &chunks, &models, &HashSet::new()))
            .collect();
        Self { rows }
    }

    #[must_use]
    pub(crate) fn find_array_of(&self, keys: &[&str]) -> Option<&Vec<Value>> {
        self.rows.iter().find_map(|row| find_array(row, keys))
    }

    #[must_use]
    pub(crate) fn find_objects(&self, keys: &[&str]) -> Vec<Map<String, Value>> {
        let mut found = Vec::new();
        for row in &self.rows {
            collect_objects(row, keys, &mut found);
        }
        found
    }
}

fn app_router_stream(doc: &Html) -> String {
    let Ok(selector) = Selector::parse("script:not([src])") else {
        return String::new();
    };
    let mut stream = String::new();
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        if !data.contains(PUSH_MARKER) {
            continue;
        }
        if let Some(content) = push_payload(&data) {
            stream.push_str(&content);
        }
    }
    stream
}

fn push_payload(data: &str) -> Option<String> {
    let start = data.find(PUSH_MARKER)? + PUSH_MARKER.len();
    let rest = data.get(start..)?;
    let end = rest.rfind(']')?;
    let push: Value = serde_json::from_str(rest.get(..=end)?).ok()?;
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

fn has_keys(map: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().all(|key| map.contains_key(*key))
}

fn find_array<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    match value {
        Value::Array(items) => {
            if let Some(first) = items.first()
                && let Value::Object(map) = first
                && has_keys(map, keys)
            {
                return Some(items);
            }
            items.iter().find_map(|child| find_array(child, keys))
        }
        Value::Object(map) => map.values().find_map(|child| find_array(child, keys)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn collect_objects(value: &Value, keys: &[&str], found: &mut Vec<Map<String, Value>>) {
    match value {
        Value::Object(map) => {
            if has_keys(map, keys) {
                found.push(map.clone());
            }
            for child in map.values() {
                collect_objects(child, keys, found);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_objects(child, keys, found);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flight(body: &str) -> Flight {
        let mut chunks = Chunks::new();
        let mut models = Models::new();
        let rows = parse_chunks(body, &mut chunks, &mut models)
            .iter()
            .map(|payload| resolve(payload, &chunks, &models, &HashSet::new()))
            .collect();
        Flight { rows }
    }

    #[test]
    fn finds_an_array_of_rows_by_their_required_keys() {
        let stream = flight(concat!(
            "1:{\"other\":1}\n",
            "2:[{\"slug\":\"a\",\"title\":\"A\",\"cover\":\"/a.webp\",\"chapters\":[]}]\n",
        ));
        let rows = stream.find_array_of(&["slug", "title", "cover", "chapters"]);
        assert_eq!(rows.map(Vec::len), Some(1));
        assert!(stream.find_array_of(&["slug", "missing"]).is_none());
    }

    #[test]
    fn collects_every_object_carrying_the_keys_in_tree_order() {
        let stream = flight(
            "1:{\"chapters\":[{\"number\":2,\"type\":\"NORMAL\"},{\"number\":1,\"type\":\"PREMIUM\"}]}\n",
        );
        let objects = stream.find_objects(&["number", "type"]);
        assert_eq!(objects.len(), 2);
        assert_eq!(
            objects
                .first()
                .unwrap()
                .get("number")
                .and_then(Value::as_i64),
            Some(2)
        );
        assert_eq!(
            objects.get(1).unwrap().get("type").and_then(Value::as_str),
            Some("PREMIUM")
        );
    }

    #[test]
    fn resolves_reference_rows_before_searching() {
        let stream = flight(concat!(
            "5:{\"slug\":\"ref\",\"title\":\"Ref\",\"cover\":\"/c.webp\",\"chapters\":[]}\n",
            "6:{\"payload\":\"$5\"}\n",
        ));
        let found = stream.find_objects(&["slug", "cover"]);
        assert!(found.len() >= 2);
        assert!(
            found
                .iter()
                .all(|row| row.get("slug").and_then(Value::as_str) == Some("ref"))
        );
    }

    #[test]
    fn decodes_date_and_undefined_markers() {
        let chunks = Chunks::new();
        let models = Models::new();
        let guard = HashSet::new();
        assert_eq!(
            resolve_string("$D2026-09-27T22:33:06.412Z", &chunks, &models, &guard),
            Some(Value::String("2026-09-27T22:33:06.412Z".to_owned()))
        );
        assert_eq!(
            resolve_string("$undefined", &chunks, &models, &guard),
            Some(Value::Null)
        );
        assert_eq!(resolve_string("plain", &chunks, &models, &guard), None);
    }

    #[test]
    fn text_pushes_are_joined_before_being_parsed() {
        let html = concat!(
            "<script>self.__next_f.push([1,\"2:[{\\\"slug\\\":\\\"a\\\",\"])</script>",
            "<script>self.__next_f.push([1,\"\\\"title\\\":\\\"A\\\"}]\"] )</script>",
        );
        let doc = Html::parse_document(html);
        let stream = Flight::from_document(&doc);
        let rows = stream.find_array_of(&["slug", "title"]);
        assert_eq!(rows.map(Vec::len), Some(1));
    }
}
