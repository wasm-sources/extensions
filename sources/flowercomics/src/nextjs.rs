use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

static NEXT_F_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)self\.__next_f\.push\(\s*(\[.*\])\s*\)\s*;?\s*$").ok());

static SCRIPT_INLINE_SEL: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("script:not([src])").ok());

static NEXT_DATA_SEL: LazyLock<Option<Selector>> =
    LazyLock::new(|| Selector::parse("script#__NEXT_DATA__").ok());

pub(crate) fn extract_from_html<T: serde::de::DeserializeOwned>(
    html: &str,
    predicate: impl Fn(&Value) -> bool,
) -> Option<T> {
    let doc = Html::parse_document(html);
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    let mut payloads = extract_app_router_payloads(&doc, &mut chunk_cache, &mut model_cache);
    if payloads.is_empty() {
        payloads = extract_pages_router_payloads(&doc);
    }
    for payload in payloads {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_value(&resolved, &predicate) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn extract_from_rsc<T: serde::de::DeserializeOwned>(
    body: &str,
    predicate: impl Fn(&Value) -> bool,
) -> Option<T> {
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    for payload in extract_rsc_payloads(body, &mut chunk_cache, &mut model_cache) {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_value(&resolved, &predicate) {
            return Some(found);
        }
    }
    None
}

fn find_value<T: serde::de::DeserializeOwned>(
    value: &Value,
    predicate: &impl Fn(&Value) -> bool,
) -> Option<T> {
    match value {
        Value::Object(_) | Value::Array(_) => {
            if predicate(value)
                && let Ok(parsed) = serde_json::from_value(value.clone())
            {
                return Some(parsed);
            }
            match value {
                Value::Object(map) => map.values().find_map(|child| find_value(child, predicate)),
                Value::Array(items) => items.iter().find_map(|child| find_value(child, predicate)),
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn extract_app_router_payloads(
    doc: &Html,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let (Some(script_selector), Some(push_regex)) =
        (SCRIPT_INLINE_SEL.as_ref(), NEXT_F_REGEX.as_ref())
    else {
        return Vec::new();
    };
    let mut stream = Vec::new();
    for script in doc.select(script_selector) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(raw) = push_regex
            .captures(&data)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str())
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
    let Some(selector) = NEXT_DATA_SEL.as_ref() else {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn has_key(key: &'static str) -> impl Fn(&Value) -> bool {
        move |value| value.get(key).is_some()
    }

    #[test]
    fn extracts_a_value_from_an_app_router_html_payload() {
        let html = r#"<html><body><script>self.__next_f.push([1,"1:T5,hello2:{\"rankingTypeName\":\"demo\",\"titles\":[{\"id\":1}]}\n"])</script></body></html>"#;
        let found: Value = extract_from_html(html, has_key("rankingTypeName")).unwrap();
        assert_eq!(*found.get("rankingTypeName").unwrap(), "demo");
        assert_eq!(
            *found
                .get("titles")
                .unwrap()
                .get(0)
                .unwrap()
                .get("id")
                .unwrap(),
            1
        );
    }

    #[test]
    fn extracts_a_value_from_a_pages_router_payload() {
        let html = r#"<html><body><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"weekdays":{"mon":[]}}}}</script></body></html>"#;
        let found: Value = extract_from_html(html, has_key("weekdays")).unwrap();
        assert!(
            found
                .get("weekdays")
                .unwrap()
                .get("mon")
                .unwrap()
                .is_array()
        );
    }

    #[test]
    fn extracts_a_value_from_a_raw_rsc_body() {
        let body = r#"1:{"weekdays":{"mon":[{"id":7,"name":"x"}]}}"#;
        let found: Value = extract_from_rsc(body, has_key("weekdays")).unwrap();
        assert_eq!(
            *found
                .get("weekdays")
                .unwrap()
                .get("mon")
                .unwrap()
                .get(0)
                .unwrap()
                .get("name")
                .unwrap(),
            "x"
        );
    }

    #[test]
    fn resolves_rsc_references_to_chunks_and_models() {
        let body = "1:{\"name\":\"$a:b\"}\na:{\"b\":\"deep\"}";
        let found: Value = extract_from_rsc(body, has_key("name")).unwrap();
        assert_eq!(*found.get("name").unwrap(), "deep");
    }

    #[test]
    fn returns_none_without_a_match() {
        let body = r#"1:{"a":1}"#;
        let found: Option<Value> = extract_from_rsc(body, has_key("missing"));
        assert!(found.is_none());
    }
}
