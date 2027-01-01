use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

const PUSH_PREFIX: &str = "self.__next_f.push(";

type Chunks = HashMap<String, String>;
type Models = HashMap<String, Value>;

pub(crate) fn extract(document: &Html, predicate: fn(&Value) -> bool) -> Option<Value> {
    let mut chunks = Chunks::new();
    let mut models = Models::new();
    let mut payloads = app_router_payloads(document, &mut chunks, &mut models);
    if payloads.is_empty() {
        payloads = pages_router_payloads(document);
    }
    for payload in payloads {
        let resolved = resolve(&payload, &chunks, &models, &HashSet::new());
        if let Some(found) = find_matching(&resolved, predicate) {
            return Some(found);
        }
    }
    None
}

fn app_router_payloads(document: &Html, chunks: &mut Chunks, models: &mut Models) -> Vec<Value> {
    let Ok(selector) = Selector::parse("script:not([src])") else {
        return Vec::new();
    };
    let mut stream: Vec<u8> = Vec::new();
    for script in document.select(&selector) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(start) = data
            .find(PUSH_PREFIX)
            .map(|index| index + PUSH_PREFIX.len())
        else {
            continue;
        };
        let (Some(push), _) = parse_json_at(&data, start) else {
            continue;
        };
        let Some(items) = push.as_array() else {
            continue;
        };
        let Some(kind) = items.first().and_then(Value::as_i64) else {
            continue;
        };
        let Some(content) = items.get(1).and_then(Value::as_str) else {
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
    rsc_payloads(&String::from_utf8_lossy(&stream), chunks, models)
}

fn pages_router_payloads(document: &Html) -> Vec<Value> {
    let Ok(selector) = Selector::parse("script#__NEXT_DATA__") else {
        return Vec::new();
    };
    let Some(script) = document.select(&selector).next() else {
        return Vec::new();
    };
    let data: String = script.text().collect();
    let Ok(root) = serde_json::from_str::<Value>(&data) else {
        return Vec::new();
    };
    let page_props = root
        .get("props")
        .and_then(|props| props.get("pageProps"))
        .cloned();
    match page_props {
        Some(props) => vec![props, root],
        None => vec![root],
    }
}

fn rsc_payloads(body: &str, chunks: &mut Chunks, models: &mut Models) -> Vec<Value> {
    let mut results = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let Some(offset) = body[pos..].find(':') else {
            break;
        };
        let colon = pos + offset;
        let id = &body[pos..colon];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            pos += 1;
            continue;
        }
        pos = colon + 1;
        if pos >= body.len() {
            break;
        }
        if body.as_bytes().get(pos) == Some(&b'T') {
            pos += 1;
            let Some(comma_offset) = body[pos..].find(',') else {
                break;
            };
            let comma = pos + comma_offset;
            let Some(byte_len) = usize::from_str_radix(&body[pos..comma], 16).ok() else {
                break;
            };
            pos = comma + 1;
            let start = pos;
            let mut bytes = 0;
            for (offset, ch) in body[start..].char_indices() {
                if bytes >= byte_len {
                    break;
                }
                bytes += ch.len_utf8();
                pos = start + offset + ch.len_utf8();
            }
            let content = body[start..pos].to_owned();
            if let Ok(element) = serde_json::from_str::<Value>(&content) {
                results.push(element);
            }
            chunks.insert(id.to_owned(), content);
        } else {
            let (element, end) = parse_json_at(body, pos);
            if let Some(element) = element {
                results.push(element.clone());
                models.insert(id.to_owned(), element);
            }
            pos = end;
        }
    }
    results
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    let bytes = body.as_bytes();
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
                    let text = &body[start..index];
                    return (serde_json::from_str(text).ok(), index);
                }
            }
            _ => {}
        }
        if depth == 0 && byte.is_ascii_whitespace() {
            let text = &body[start..index - 1];
            return (serde_json::from_str(text).ok(), index);
        }
    }
    (None, index)
}

fn resolve(
    element: &Value,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Value {
    match element {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, value) in map {
                out.insert(key.clone(), resolve(value, chunks, models, resolving));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| resolve(item, chunks, models, resolving))
                .collect(),
        ),
        Value::String(text) => resolve_string(text, element, chunks, models, resolving),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other.clone(),
    }
}

fn resolve_string(
    text: &str,
    original: &Value,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Value {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes.first() != Some(&b'$') {
        return original.clone();
    }
    match text {
        "$undefined" => return Value::Null,
        "$Infinity" | "$-Infinity" | "$NaN" | "$-0" => {
            return Value::String(text[1..].to_owned());
        }
        _ => {}
    }
    let tail = &text[2..];
    match bytes.get(1).copied().unwrap_or_default() {
        b'$' => Value::String(text[1..].to_owned()),
        b'D' | b'n' => Value::String(tail.to_owned()),
        b'Q' => {
            resolve_map_ref(tail, chunks, models, resolving).unwrap_or_else(|| original.clone())
        }
        b'W' => {
            resolve_set_ref(tail, chunks, models, resolving).unwrap_or_else(|| original.clone())
        }
        b'L' | b'@' => {
            resolve_model_ref(tail, chunks, models, resolving).unwrap_or_else(|| original.clone())
        }
        _ => resolve_model_ref(&text[1..], chunks, models, resolving)
            .unwrap_or_else(|| original.clone()),
    }
}

fn resolve_model_ref(
    reference: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    let segments: Vec<&str> = reference.split(':').collect();
    let id = segments.first()?;
    if segments.len() == 1
        && let Some(chunk) = chunks.get(*id)
    {
        return Some(Value::String(chunk.clone()));
    }
    if resolving.contains(*id) {
        return None;
    }
    let mut guard: HashSet<String> = resolving.clone();
    guard.insert((*id).to_owned());
    let mut value = models.get(*id)?.clone();
    for segment in segments.iter().skip(1) {
        if let Value::String(text) = &value
            && text.starts_with('$')
        {
            value = resolve(&value, chunks, models, &guard);
        }
        let walked = walk_segment(&value, segment)?;
        value = walked;
    }
    Some(resolve(&value, chunks, models, &guard))
}

fn walk_segment(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) => {
            let react_element =
                items.len() >= 4 && items.first() == Some(&Value::String("$".to_owned()));
            if react_element {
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

fn resolve_map_ref(
    id: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let entries = models.get(id)?.clone();
    if !entries.is_array() {
        return None;
    }
    let mut guard: HashSet<String> = resolving.clone();
    guard.insert(id.to_owned());
    let resolved = resolve(&entries, chunks, models, &guard);
    let Value::Array(items) = resolved else {
        return None;
    };
    let mut out = Map::new();
    for item in items {
        let Value::Array(pair) = item else {
            continue;
        };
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
        out.insert(key, pair.get(1)?.clone());
    }
    Some(Value::Object(out))
}

fn resolve_set_ref(
    id: &str,
    chunks: &Chunks,
    models: &Models,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let values = models.get(id)?.clone();
    if !values.is_array() {
        return None;
    }
    let mut guard: HashSet<String> = resolving.clone();
    guard.insert(id.to_owned());
    Some(resolve(&values, chunks, models, &guard))
}

fn find_matching(payload: &Value, predicate: fn(&Value) -> bool) -> Option<Value> {
    if !payload.is_object() && !payload.is_array() {
        return None;
    }
    if predicate(payload) {
        return Some(payload.clone());
    }
    let children: Vec<&Value> = match payload {
        Value::Object(map) => map.values().collect(),
        Value::Array(items) => items.iter().collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    };
    for child in children {
        if let Some(found) = find_matching(child, predicate) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_react_flight_markers() {
        let chunks = Chunks::new();
        let models = Models::new();
        let resolving = HashSet::new();
        assert_eq!(
            resolve(
                &Value::String("$undefined".to_owned()),
                &chunks,
                &models,
                &resolving
            ),
            Value::Null
        );
        assert_eq!(
            resolve(
                &Value::String("$D2026-09-09T16:56:15.069Z".to_owned()),
                &chunks,
                &models,
                &resolving
            ),
            Value::String("2026-09-09T16:56:15.069Z".to_owned())
        );
        assert_eq!(
            resolve(
                &Value::String("$$plain".to_owned()),
                &chunks,
                &models,
                &resolving
            ),
            Value::String("$plain".to_owned())
        );
        assert_eq!(
            resolve(
                &Value::String("unchanged".to_owned()),
                &chunks,
                &models,
                &resolving
            ),
            Value::String("unchanged".to_owned())
        );
    }

    #[test]
    fn resolves_map_references() {
        let chunks = Chunks::new();
        let mut models = Models::new();
        models.insert(
            "a".to_owned(),
            serde_json::json!([["slug", "coat-check-night"], ["total", 6]]),
        );
        let resolved = resolve(
            &Value::String("$Qa".to_owned()),
            &chunks,
            &models,
            &HashSet::new(),
        );
        assert_eq!(
            *resolved.get("slug").unwrap(),
            Value::String("coat-check-night".to_owned())
        );
        assert_eq!(*resolved.get("total").unwrap(), serde_json::json!(6));
    }

    #[test]
    fn resolves_paths_into_models() {
        let chunks = Chunks::new();
        let mut models = Models::new();
        models.insert("b".to_owned(), serde_json::json!({"data": {"slug": "x"}}));
        let resolved = resolve(
            &Value::String("$b:data:slug".to_owned()),
            &chunks,
            &models,
            &HashSet::new(),
        );
        assert_eq!(resolved, Value::String("x".to_owned()));
    }

    #[test]
    fn parses_a_json_value_at_an_offset() {
        let body = "[1,\"a\"] rest";
        let (element, end) = parse_json_at(body, 0);
        assert_eq!(element, Some(serde_json::json!([1, "a"])));
        assert_eq!(&body[end..], " rest");
    }

    #[test]
    fn rsc_rows_are_parsed_in_order() {
        let mut chunks = Chunks::new();
        let mut models = Models::new();
        let body = "1:{\"a\":1}\nb:[\"x\"]\n";
        let rows = rsc_payloads(body, &mut chunks, &mut models);
        assert_eq!(rows.len(), 2);
        assert_eq!(*rows.first().unwrap(), serde_json::json!({"a": 1}));
        assert_eq!(*models.get("b").unwrap(), serde_json::json!(["x"]));
    }

    #[test]
    fn matching_walks_into_nested_arrays() {
        let payload = serde_json::json!({"x": [{"deep": true}]});
        let found = find_matching(&payload, |value| {
            value.get("deep").and_then(Value::as_bool) == Some(true)
        });
        assert_eq!(found, Some(serde_json::json!({"deep": true})));
    }
}
