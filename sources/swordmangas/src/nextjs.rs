use std::collections::{HashMap, HashSet};

use ext_common::api::SourceError;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

type Chunks = HashMap<String, String>;
type Models = HashMap<String, Value>;

pub(crate) fn extract<T>(
    html: &str,
    predicate: &dyn Fn(&Map<String, Value>) -> bool,
) -> Result<Option<T>, SourceError>
where
    T: DeserializeOwned,
{
    let stream = app_router_stream(html)?;
    let mut chunks = Chunks::new();
    let mut models = Models::new();
    for payload in parse_chunks(&stream, &mut chunks, &mut models) {
        let resolved = resolve(&payload, &chunks, &models, &HashSet::new());
        if let Some(found) = find_matching(&resolved, predicate) {
            let value = serde_json::from_value(found.clone())
                .map_err(|error| SourceError::Other(format!("next.js payload: {error}")))?;
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn find_matching<'a>(
    value: &'a Value,
    predicate: &dyn Fn(&Map<String, Value>) -> bool,
) -> Option<&'a Value> {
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

fn app_router_stream(html: &str) -> Result<String, SourceError> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script:not([src])")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut stream = String::new();
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        if let Some(payload) = push_payload(&data) {
            stream.push_str(&payload);
        }
    }
    Ok(stream)
}

fn push_payload(data: &str) -> Option<String> {
    const MARKER: &str = "self.__next_f.push(";
    let start = data.rfind(MARKER)? + MARKER.len();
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
            position = end;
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
    let rest = text.strip_prefix('$')?;
    if rest.is_empty() {
        return None;
    }
    match text {
        "$undefined" => return Some(Value::Null),
        "$Infinity" | "$-Infinity" | "$NaN" | "$-0" => return Some(Value::String(rest.to_owned())),
        _ => {}
    }
    let marker = rest.chars().next()?;
    let after = rest.get(1..)?;
    match marker {
        '$' => Some(Value::String(rest.to_owned())),
        'D' | 'n' => Some(Value::String(after.to_owned())),
        'Q' => resolve_map(after, chunks, models, resolving),
        'W' => resolve_set(after, chunks, models, resolving),
        'L' | '@' => resolve_model(after, chunks, models, resolving),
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

    fn from_stream(stream: &str) -> Result<Option<Row>, SourceError> {
        let mut chunks = Chunks::new();
        let mut models = Models::new();
        for payload in parse_chunks(stream, &mut chunks, &mut models) {
            let resolved = resolve(&payload, &chunks, &models, &HashSet::new());
            if let Some(found) = find_matching(&resolved, &has_row) {
                let row = serde_json::from_value(found.clone())
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    #[test]
    fn extracts_a_row_from_the_flight_stream() {
        let stream = concat!(
            "1:\"$Sreact.fragment\"\n",
            "2:[\"$\",\"div\",null,{\"payload\":{\"title\":\"All or nothing\",\"total\":3}}]\n",
            "3:T4,{\"title\":\"x\",\"total\":9}\n",
        );
        let row = from_stream(stream).unwrap().unwrap();
        assert_eq!(row.title, "All or nothing");
        assert_eq!(row.total, 3);
    }

    #[test]
    fn resolves_model_references() {
        let stream = concat!(
            "5:{\"title\":\"referenced\",\"total\":7}\n",
            "6:{\"payload\":\"$5\"}\n",
        );
        let row = from_stream(stream).unwrap().unwrap();
        assert_eq!(row.title, "referenced");
        assert_eq!(row.total, 7);
    }

    #[test]
    fn resolves_flight_value_markers() {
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
            Some(Value::String("$escaped".to_owned()))
        );
        assert_eq!(resolve_string("plain", &chunks, &models, &guard), None);
    }

    #[test]
    fn pushes_are_read_out_of_inline_scripts() {
        let html = concat!(
            r#"<html><body>"#,
            r#"<script>self.__next_f.push([1,"1:{\"a\":\"b\"}\n"])</script>"#,
            r#"</body></html>"#,
        );
        assert_eq!(app_router_stream(html).unwrap(), "1:{\"a\":\"b\"}\n");
    }
}
