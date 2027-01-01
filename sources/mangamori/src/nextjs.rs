use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use scraper::{Html, Selector};
use serde_json::Value;

const PUSH_MARKER: &str = "self.__next_f.push";

pub(crate) fn extract_next_js(doc: &Html, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let scripts = Selector::parse("script:not([src])").ok()?;
    let mut chunks = HashMap::new();
    let mut models = HashMap::new();
    let mut stream: Vec<u8> = Vec::new();
    for script in doc.select(&scripts) {
        let text: String = script.text().collect();
        if !text.contains(PUSH_MARKER) {
            continue;
        }
        let Some(push) = parse_push(&text) else {
            continue;
        };
        let Some(kind) = push.first().and_then(Value::as_i64) else {
            continue;
        };
        let Some(content) = push.get(1).and_then(Value::as_str) else {
            continue;
        };
        match kind {
            1 => stream.extend_from_slice(content.as_bytes()),
            3 => {
                if let Ok(bytes) = STANDARD.decode(content) {
                    stream.extend_from_slice(&bytes);
                }
            }
            _ => {}
        }
    }
    let body = String::from_utf8_lossy(&stream);
    for payload in rsc_payloads(&body, &mut chunks, &mut models) {
        let resolved = resolve_refs(&payload, &chunks, &models, &HashSet::new());
        if let Some(found) = find_value(&resolved, predicate) {
            return Some(found);
        }
    }
    None
}

fn parse_push(text: &str) -> Option<Vec<Value>> {
    let start = text.rfind(PUSH_MARKER)?;
    let rest = &text[start..];
    let open = rest.find('[')?;
    let close = rest.rfind(']')?;
    serde_json::from_str(rest.get(open..=close)?).ok()
}

fn find_value(payload: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if !payload.is_object() && !payload.is_array() {
        return None;
    }
    if predicate(payload) {
        return Some(payload.clone());
    }
    match payload {
        Value::Object(map) => map.values().find_map(|child| find_value(child, predicate)),
        Value::Array(items) => items.iter().find_map(|child| find_value(child, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn is_hex_byte(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

fn read_t_chunk(body: &[u8], position: usize) -> Option<(usize, String)> {
    let comma = body
        .get(position..)?
        .iter()
        .position(|byte| *byte == b',')?
        + position;
    let length = std::str::from_utf8(body.get(position..comma)?).ok()?;
    let byte_len = usize::from_str_radix(length, 16).ok()?;
    let start = comma + 1;
    let end = start.checked_add(byte_len)?;
    if end > body.len() {
        return None;
    }
    let content = String::from_utf8_lossy(body.get(start..end)?).into_owned();
    Some((end, content))
}

fn json_end(body: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, byte) in body.iter().enumerate().skip(start) {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'{' | b'[' if !in_string => depth += 1,
            b'}' | b']' if !in_string => {
                depth -= 1;
                if depth == 0 {
                    return Some(offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn rsc_payloads(
    body: &str,
    chunks: &mut HashMap<String, String>,
    models: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let bytes = body.as_bytes();
    let mut payloads = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        let Some(rest) = bytes.get(position..) else {
            break;
        };
        let Some(offset) = rest.iter().position(|byte| *byte == b':') else {
            break;
        };
        let colon = position + offset;
        let id = &body[position..colon];
        if id.is_empty() || !id.bytes().all(is_hex_byte) {
            position += 1;
            continue;
        }
        position = colon + 1;
        let Some(current) = bytes.get(position) else {
            break;
        };
        if *current == b'T' {
            let Some((end, content)) = read_t_chunk(bytes, position + 1) else {
                break;
            };
            position = end;
            if let Ok(value) = serde_json::from_str(&content) {
                payloads.push(value);
            }
            chunks.insert(id.to_owned(), content);
        } else {
            let Some(end) = json_end(bytes, position) else {
                break;
            };
            if let Ok(value) = serde_json::from_str::<Value>(&body[position..end]) {
                models.insert(id.to_owned(), value.clone());
                payloads.push(value);
            }
            position = end;
        }
    }
    payloads
}

fn resolve_refs(
    element: &Value,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Value {
    match element {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), resolve_refs(value, chunks, models, resolving)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| resolve_refs(item, chunks, models, resolving))
                .collect(),
        ),
        Value::String(text) if text.len() >= 2 && text.starts_with('$') => {
            resolve_string(text, chunks, models, resolving, element)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => element.clone(),
    }
}

fn resolve_string(
    text: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
    original: &Value,
) -> Value {
    let plain = |value: &str| Value::String(value.to_owned());
    let second = text.as_bytes().get(1).copied().unwrap_or_default();
    match text {
        "$undefined" => Value::Null,
        "$Infinity" | "$-Infinity" | "$NaN" | "$-0" => plain(&text[1..]),
        _ => {
            match second {
                b'$' => plain(&text[1..]),
                b'D' | b'n' => plain(&text[2..]),
                b'Q' => map_ref(&text[2..], chunks, models, resolving)
                    .unwrap_or_else(|| original.clone()),
                b'W' => set_ref(&text[2..], chunks, models, resolving)
                    .unwrap_or_else(|| original.clone()),
                b'L' | b'@' => model_ref(&text[2..], chunks, models, resolving)
                    .unwrap_or_else(|| original.clone()),
                _ => model_ref(&text[1..], chunks, models, resolving)
                    .unwrap_or_else(|| original.clone()),
            }
        }
    }
}

fn model_ref(
    reference: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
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
    let mut guard: HashSet<String> = resolving.clone();
    guard.insert(id.to_owned());
    let mut value = models.get(id)?.clone();
    for segment in segments.iter().skip(1) {
        if let Value::String(text) = &value
            && text.starts_with('$')
        {
            value = resolve_refs(&value, chunks, models, &guard);
        }
        value = walk_segment(&value, segment)?;
    }
    Some(resolve_refs(&value, chunks, models, &guard))
}

fn walk_segment(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) => {
            let named = items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$");
            if named {
                match segment {
                    "type" => items.get(1).cloned(),
                    "key" => items.get(2).cloned(),
                    "props" => items.get(3).cloned(),
                    other => other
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

fn map_ref(
    id: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let entries = models.get(id)?.as_array()?;
    let mut guard: HashSet<String> = resolving.clone();
    guard.insert(id.to_owned());
    let resolved = resolve_refs(&Value::Array(entries.clone()), chunks, models, &guard);
    let mut object = serde_json::Map::new();
    for pair in resolved.as_array()? {
        let pair = pair.as_array()?;
        if pair.len() != 2 {
            continue;
        }
        let key = match pair.first()? {
            Value::String(text) => text.clone(),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => other.to_string(),
        };
        object.insert(key, pair.get(1)?.clone());
    }
    Some(Value::Object(object))
}

fn set_ref(
    id: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let values = models.get(id)?.as_array()?;
    let mut guard: HashSet<String> = resolving.clone();
    guard.insert(id.to_owned());
    Some(resolve_refs(
        &Value::Array(values.clone()),
        chunks,
        models,
        &guard,
    ))
}

pub(crate) fn has_fields(keys: &'static [&'static str]) -> impl Fn(&Value) -> bool {
    move |payload: &Value| {
        payload
            .as_object()
            .is_some_and(|object| keys.iter().all(|key| object.get(*key).is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(stream: &str) -> Html {
        let escaped = serde_json::to_string(&Value::String(stream.to_owned())).unwrap();
        Html::parse_document(&format!(
            "<html><body><script>self.__next_f.push([1,{escaped}])</script></body></html>"
        ))
    }

    #[test]
    fn finds_an_inline_object_in_the_stream() {
        let html = page("0:[\"$\",\"div\"]\n1:{\"chapters\":[],\"rawChapters\":[]}\n");
        let found =
            extract_next_js(&html, &has_fields(&["chapters", "rawChapters"])).expect("payload");
        assert_eq!(*found.get("chapters").unwrap(), Value::Array(vec![]));
    }

    #[test]
    fn joins_every_push_and_skips_payloads_without_the_script() {
        let html = Html::parse_document("<html><body><p>nothing</p></body></html>");
        assert!(extract_next_js(&html, &has_fields(&["chapters"])).is_none());
    }

    #[test]
    fn resolves_outlined_references() {
        let html = page(
            "1:[\"$2\"]\n2:{\"chapter\":{\"pages\":[]},\"encryptedMap\":\"x\",\"mapNonce\":\"y\"}\n",
        );
        let found = extract_next_js(&html, &has_fields(&["chapter", "encryptedMap", "mapNonce"]))
            .expect("payload");
        assert_eq!(
            *found.get("encryptedMap").unwrap(),
            Value::String("x".to_owned())
        );
    }

    #[test]
    fn resolves_reference_paths_and_escapes() {
        let html = page(
            "1:{\"props\":\"$2:props\",\"other\":\"$$cash\"}\n2:[\"$\",\"div\",null,{\"title\":\"x\"}]\n",
        );
        let found =
            extract_next_js(&html, &|value: &Value| value.get("props").is_some()).expect("payload");
        assert_eq!(
            *found.get("props").unwrap().get("title").unwrap(),
            Value::String("x".to_owned())
        );
        assert_eq!(
            *found.get("other").unwrap(),
            Value::String("$cash".to_owned())
        );
    }
}
