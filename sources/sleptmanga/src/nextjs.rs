use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

static NEXT_F_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)self\.__next_f\.push\(\s*(\[.*\])\s*\)\s*;?\s*$").ok());

static SCRIPT_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("script:not([src])").ok());

static NEXT_DATA_SELECTOR: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("script#__NEXT_DATA__").ok());

pub(crate) fn extract_rsc(body: &str, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    for payload in extract_rsc_payloads(body, &mut chunk_cache, &mut model_cache) {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_value(&resolved, predicate) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn extract(html: &str, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let doc = Html::parse_document(html);
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    let mut payloads = extract_app_router_payloads(&doc, &mut chunk_cache, &mut model_cache);
    if payloads.is_empty() {
        payloads = extract_pages_router_payloads(&doc);
    }
    for payload in payloads {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_value(&resolved, predicate) {
            return Some(found);
        }
    }
    None
}

fn find_value(value: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if !value.is_object() && !value.is_array() {
        return None;
    }
    if predicate(value) {
        return Some(value.clone());
    }
    match value {
        Value::Object(map) => map.values().find_map(|child| find_value(child, predicate)),
        Value::Array(items) => items.iter().find_map(|child| find_value(child, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn extract_app_router_payloads(
    doc: &Html,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let Some(selector) = SCRIPT_SELECTOR.as_ref() else {
        return Vec::new();
    };
    let mut stream = Vec::new();
    for script in doc.select(selector) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(raw) = NEXT_F_REGEX
            .as_ref()
            .and_then(|regex| regex.captures(&data))
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str())
        else {
            continue;
        };
        let Ok(Value::Array(push)) = serde_json::from_str::<Value>(raw) else {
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
                if let Ok(decoded) = STANDARD.decode(content) {
                    stream.extend_from_slice(&decoded);
                }
            }
            _ => {}
        }
    }
    let body = String::from_utf8_lossy(&stream);
    extract_rsc_payloads(&body, chunk_cache, model_cache)
}

fn extract_pages_router_payloads(doc: &Html) -> Vec<Value> {
    let Some(selector) = NEXT_DATA_SELECTOR.as_ref() else {
        return Vec::new();
    };
    let Some(script) = doc.select(selector).next() else {
        return Vec::new();
    };
    let data: String = script.text().collect();
    let Ok(root) = serde_json::from_str::<Value>(&data) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(page_props) = root.pointer("/props/pageProps") {
        out.push(page_props.clone());
    }
    out.push(root);
    out
}

fn extract_rsc_payloads(
    body: &str,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let mut results = Vec::new();
    let bytes = body.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(relative_colon) = body[pos..].find(':') else {
            break;
        };
        let colon = pos + relative_colon;
        let id = &body[pos..colon];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            pos = next_char_boundary(body, pos + 1);
            continue;
        }
        pos = colon + 1;
        if pos >= bytes.len() {
            break;
        }
        if bytes.get(pos) == Some(&b'T') {
            pos += 1;
            let Some(relative_comma) = body[pos..].find(',') else {
                break;
            };
            let comma = pos + relative_comma;
            let Ok(byte_len) = usize::from_str_radix(&body[pos..comma], 16) else {
                break;
            };
            pos = comma + 1;
            let end = floor_char_boundary(body, (pos + byte_len).min(bytes.len()));
            let chunk = &body[pos..end];
            chunk_cache.insert(id.to_owned(), chunk.to_owned());
            if let Ok(value) = serde_json::from_str::<Value>(chunk) {
                results.push(value);
            }
            pos = end;
        } else {
            let (element, end) = parse_json_at(body, pos);
            if let Some(element) = element {
                model_cache.insert(id.to_owned(), element.clone());
                results.push(element);
            }
            pos = end;
        }
    }
    results
}

fn next_char_boundary(text: &str, mut index: usize) -> usize {
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    if start >= body.len() {
        return (None, start);
    }
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escape = false;
    for (relative, character) in body[start..].char_indices() {
        let next = start + relative + character.len_utf8();
        if escape {
            escape = false;
            continue;
        }
        if character == '\\' && in_string {
            escape = true;
            continue;
        }
        if character == '"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        match character {
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return (serde_json::from_str(&body[start..next]).ok(), next);
                }
            }
            _ if depth == 0 && character.is_whitespace() => {
                let end = start + relative;
                return (serde_json::from_str(&body[start..end]).ok(), next);
            }
            _ => {}
        }
    }
    (serde_json::from_str(&body[start..]).ok(), body.len())
}

fn resolve_refs(
    value: &Value,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, child)| {
                    (
                        key.clone(),
                        resolve_refs(child, chunk_cache, model_cache, resolving),
                    )
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|child| resolve_refs(child, chunk_cache, model_cache, resolving))
                .collect(),
        ),
        Value::String(text) if text.starts_with('$') && text.len() >= 2 => {
            resolve_string_ref(text, chunk_cache, model_cache, resolving)
                .unwrap_or_else(|| value.clone())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
    }
}

fn resolve_string_ref(
    raw: &str,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if raw == "$undefined" {
        return Some(Value::Null);
    }
    if matches!(raw, "$Infinity" | "$-Infinity" | "$NaN" | "$-0") {
        return Some(Value::String(raw[1..].to_owned()));
    }
    let rest = &raw[1..];
    match rest.as_bytes().first().copied()? {
        b'$' => Some(Value::String(rest.to_owned())),
        b'D' | b'n' => Some(Value::String(rest[1..].to_owned())),
        b'Q' => resolve_map_ref(&rest[1..], chunk_cache, model_cache, resolving),
        b'W' => resolve_set_ref(&rest[1..], chunk_cache, model_cache, resolving),
        b'L' | b'@' => resolve_model_ref(&rest[1..], chunk_cache, model_cache, resolving),
        _ => resolve_model_ref(rest, chunk_cache, model_cache, resolving),
    }
}

fn resolve_model_ref(
    reference: &str,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    let mut parts = reference.split(':');
    let id = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty()
        && let Some(chunk) = chunk_cache.get(id)
    {
        return Some(Value::String(chunk.clone()));
    }
    if resolving.contains(id) {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let mut current = model_cache.get(id)?.clone();
    for segment in rest {
        if current.as_str().is_some_and(|text| text.starts_with('$')) {
            current = resolve_refs(&current, chunk_cache, model_cache, &guard);
        }
        current = walk_segment(&current, segment)?.clone();
    }
    Some(resolve_refs(&current, chunk_cache, model_cache, &guard))
}

fn walk_segment<'a>(value: &'a Value, segment: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(segment),
        Value::Array(items) => {
            if items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$") {
                match segment {
                    "type" => items.get(1),
                    "key" => items.get(2),
                    "props" => items.get(3),
                    _ => segment
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| items.get(index)),
                }
            } else {
                segment
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get(index))
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn resolve_map_ref(
    id: &str,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let entries = model_cache.get(id)?.as_array()?;
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let mut out = Map::new();
    for entry in entries {
        let resolved = resolve_refs(entry, chunk_cache, model_cache, &guard);
        let Some(pair) = resolved.as_array().filter(|pair| pair.len() == 2) else {
            continue;
        };
        let raw_key = pair.first()?;
        let key = raw_key
            .as_str()
            .map_or_else(|| raw_key.to_string(), str::to_owned);
        out.insert(key, pair.get(1)?.clone());
    }
    Some(Value::Object(out))
}

fn resolve_set_ref(
    id: &str,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let values = model_cache.get(id)?;
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    Some(resolve_refs(values, chunk_cache, model_cache, &guard))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_outlined_models_from_the_flight_stream() {
        let html = "<html><body><script>self.__next_f.push([1,\"1:T5,hello2:{\\\"titulo\\\":\\\"$1\\\",\\\"capitulos\\\":[]}\\n\"])</script></body></html>";
        let found = extract(html, &|value| {
            value.get("capitulos").is_some_and(Value::is_array)
        });
        let found = found.expect("payload");
        assert_eq!(*found.get("titulo").unwrap(), "hello");
    }

    #[test]
    fn reads_the_pages_router_payload() {
        let html = r#"<html><body><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"obra":{"slug":"demo"},"ehNovel":false}}}</script></body></html>"#;
        let found = extract(html, &|value| value.get("ehNovel").is_some());
        assert_eq!(
            *found
                .expect("payload")
                .get("obra")
                .unwrap()
                .get("slug")
                .unwrap(),
            "demo"
        );
    }
}
