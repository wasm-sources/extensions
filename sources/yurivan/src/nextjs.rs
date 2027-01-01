use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

#[must_use]
pub(crate) fn extract(body: &str, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    for payload in extract_rsc_payloads(body, &mut chunk_cache, &mut model_cache) {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_matching(&resolved, predicate) {
            return Some(found);
        }
    }
    None
}

fn find_matching(value: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    match value {
        Value::Object(map) => {
            if predicate(value) {
                return Some(value.clone());
            }
            map.values()
                .find_map(|child| find_matching(child, predicate))
        }
        Value::Array(items) => {
            if predicate(value) {
                return Some(value.clone());
            }
            items
                .iter()
                .find_map(|child| find_matching(child, predicate))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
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
        let Some(rel_colon) = body[pos..].find(':') else {
            break;
        };
        let colon = pos + rel_colon;
        let id = &body[pos..colon];
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            pos = next_char_boundary(body, pos + 1);
            continue;
        }
        pos = colon + 1;
        if pos >= bytes.len() {
            break;
        }
        if bytes.get(pos) == Some(&b'T') {
            pos += 1;
            let Some(rel_comma) = body[pos..].find(',') else {
                break;
            };
            let comma = pos + rel_comma;
            let Ok(byte_len) = usize::from_str_radix(&body[pos..comma], 16) else {
                break;
            };
            pos = comma + 1;
            let end = (pos + byte_len).min(bytes.len());
            let end = floor_char_boundary(body, end);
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

fn next_char_boundary(s: &str, mut index: usize) -> usize {
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    while index > 0 && !s.is_char_boundary(index) {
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
    for (rel_idx, ch) in body[start..].char_indices() {
        let next = start + rel_idx + ch.len_utf8();
        if escape {
            escape = false;
            continue;
        }
        if ch == '\\' && in_string {
            escape = true;
            continue;
        }
        if ch == '"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        match ch {
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return (serde_json::from_str(&body[start..next]).ok(), next);
                }
            }
            _ if depth == 0 && ch.is_whitespace() => {
                let end = start + rel_idx;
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
        Value::Object(map) => {
            let resolved = map
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        resolve_refs(v, chunk_cache, model_cache, resolving),
                    )
                })
                .collect();
            Value::Object(resolved)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| resolve_refs(v, chunk_cache, model_cache, resolving))
                .collect(),
        ),
        Value::String(s) if s.starts_with('$') && s.len() >= 2 => {
            resolve_string_ref(s, chunk_cache, model_cache, resolving)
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
        if current.as_str().is_some_and(|s| s.starts_with('$')) {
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
                    _ => segment.parse::<usize>().ok().and_then(|idx| items.get(idx)),
                }
            } else {
                segment.parse::<usize>().ok().and_then(|idx| items.get(idx))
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
        let Some([raw_key, value]) = resolved.as_array().map(Vec::as_slice) else {
            continue;
        };
        let key = raw_key
            .as_str()
            .map_or_else(|| raw_key.to_string(), str::to_owned);
        out.insert(key, value.clone());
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
