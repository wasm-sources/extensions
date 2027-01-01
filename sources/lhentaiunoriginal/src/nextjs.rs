use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

static NEXT_F_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)self\.__next_f\.push\(\s*(\[.*])\s*\)\s*;?\s*$").ok());

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn find(
    document: &Html,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<Option<Value>, SourceError> {
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    let mut payloads = app_router_payloads(document, &mut chunk_cache, &mut model_cache)?;
    if payloads.is_empty() {
        payloads = pages_router_payloads(document)?;
    }
    for payload in payloads {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_value(&resolved, predicate) {
            return Ok(Some(found));
        }
    }
    Ok(None)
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

fn app_router_payloads(
    document: &Html,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Result<Vec<Value>, SourceError> {
    let selector = parse_selector("script:not([src])")?;
    let mut stream = Vec::new();
    for script in document.select(&selector) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(raw) = NEXT_F_REGEX
            .as_ref()
            .and_then(|regex| regex.captures(&data))
            .and_then(|captures| captures.get(1))
            .map(|capture| capture.as_str())
        else {
            continue;
        };
        let Ok(Value::Array(push)) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let Some(content) = push.get(1).and_then(Value::as_str) else {
            continue;
        };
        match push.first().and_then(Value::as_i64) {
            Some(1) => stream.extend_from_slice(content.as_bytes()),
            Some(3) => {
                if let Ok(decoded) = STANDARD.decode(content) {
                    stream.extend_from_slice(&decoded);
                }
            }
            _ => {}
        }
    }
    let body = String::from_utf8_lossy(&stream);
    Ok(rsc_payloads(&body, chunk_cache, model_cache))
}

fn pages_router_payloads(document: &Html) -> Result<Vec<Value>, SourceError> {
    let selector = parse_selector("script#__NEXT_DATA__")?;
    let Some(script) = document.select(&selector).next() else {
        return Ok(Vec::new());
    };
    let data: String = script.text().collect();
    let Ok(root) = serde_json::from_str::<Value>(&data) else {
        return Ok(Vec::new());
    };
    let mut payloads = Vec::new();
    if let Some(page_props) = root.get("props").and_then(|props| props.get("pageProps")) {
        payloads.push(page_props.clone());
    }
    payloads.push(root);
    Ok(payloads)
}

fn rsc_payloads(
    body: &str,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let mut results = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let Some(relative) = body[pos..].find(':') else {
            break;
        };
        let colon = pos + relative;
        let id = &body[pos..colon];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            pos = next_char_boundary(body, pos);
            continue;
        }
        pos = colon + 1;
        if pos >= body.len() {
            break;
        }
        if body[pos..].starts_with('T') {
            pos += 1;
            let Some(relative) = body[pos..].find(',') else {
                break;
            };
            let comma = pos + relative;
            let Ok(byte_length) = usize::from_str_radix(&body[pos..comma], 16) else {
                break;
            };
            pos = comma + 1;
            let start = pos;
            let mut bytes = 0;
            for (offset, character) in body[start..].char_indices() {
                if bytes >= byte_length {
                    pos = start + offset;
                    break;
                }
                bytes += character.len_utf8();
                pos = start + offset + character.len_utf8();
            }
            let content = &body[start..pos];
            chunk_cache.insert(id.to_owned(), content.to_owned());
            if let Ok(parsed) = serde_json::from_str::<Value>(content) {
                results.push(parsed);
            }
        } else {
            let (element, end) = parse_json_at(body, pos);
            if let Some(value) = element {
                results.push(value.clone());
                model_cache.insert(id.to_owned(), value);
            }
            pos = end;
        }
    }
    results
}

fn next_char_boundary(text: &str, pos: usize) -> usize {
    text[pos..]
        .chars()
        .next()
        .map_or(text.len(), |character| pos + character.len_utf8())
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    if start >= body.len() {
        return (None, start);
    }
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escape = false;
    for (offset, character) in body[start..].char_indices() {
        let next = start + offset + character.len_utf8();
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
                    return (serde_json::from_str::<Value>(&body[start..next]).ok(), next);
                }
            }
            _ => {}
        }
        if depth == 0 && character.is_whitespace() {
            let end = start + offset;
            return (serde_json::from_str::<Value>(&body[start..end]).ok(), next);
        }
    }
    (None, body.len())
}

fn resolve_refs(
    element: &Value,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Value {
    match element {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, value) in map {
                out.insert(
                    key.clone(),
                    resolve_refs(value, chunk_cache, model_cache, resolving),
                );
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| resolve_refs(item, chunk_cache, model_cache, resolving))
                .collect(),
        ),
        Value::String(text) => resolve_string_ref(text, chunk_cache, model_cache, resolving)
            .unwrap_or_else(|| element.clone()),
        Value::Null | Value::Bool(_) | Value::Number(_) => element.clone(),
    }
}

fn resolve_string_ref(
    text: &str,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    let rest = text.strip_prefix('$')?;
    if rest.is_empty() {
        return None;
    }
    if text == "$undefined" {
        return Some(Value::Null);
    }
    if matches!(text, "$Infinity" | "$-Infinity" | "$NaN" | "$-0") {
        return Some(Value::String(rest.to_owned()));
    }
    let mut characters = rest.chars();
    let tag = characters.next()?;
    let after = characters.as_str();
    match tag {
        '$' => Some(Value::String(rest.to_owned())),
        'D' | 'n' => Some(Value::String(after.to_owned())),
        'Q' => resolve_map_ref(after, chunk_cache, model_cache, resolving),
        'W' => resolve_set_ref(after, chunk_cache, model_cache, resolving),
        'L' | '@' => resolve_model_ref(after, chunk_cache, model_cache, resolving),
        _ => resolve_model_ref(rest, chunk_cache, model_cache, resolving),
    }
}

fn resolve_model_ref(
    reference: &str,
    chunk_cache: &HashMap<String, String>,
    model_cache: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    let segments: Vec<&str> = reference.split(':').collect();
    let id = *segments.first()?;
    if segments.len() == 1
        && let Some(chunk) = chunk_cache.get(id)
    {
        return Some(Value::String(chunk.clone()));
    }
    if resolving.contains(id) {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let mut value = model_cache.get(id)?.clone();
    for segment in segments.iter().skip(1) {
        if let Value::String(text) = &value
            && text.starts_with('$')
        {
            value = resolve_refs(&value, chunk_cache, model_cache, &guard);
        }
        value = walk_segment(&value, segment)?.clone();
    }
    Some(resolve_refs(&value, chunk_cache, model_cache, &guard))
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
    let entries = model_cache.get(id)?;
    if !entries.is_array() {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let Value::Array(resolved) = resolve_refs(entries, chunk_cache, model_cache, &guard) else {
        return None;
    };
    let mut map = Map::new();
    for pair in resolved {
        if let Value::Array(items) = pair
            && let [key_value, map_value] = items.as_slice()
        {
            let key = key_value
                .as_str()
                .map_or_else(|| key_value.to_string(), ToOwned::to_owned);
            map.insert(key, map_value.clone());
        }
    }
    Some(Value::Object(map))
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
    if !values.is_array() {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    Some(resolve_refs(values, chunk_cache, model_cache, &guard))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_gallery(value: &Value) -> bool {
        value.get("sourceId").is_some()
            && value.get("id").and_then(Value::as_str) == Some("1322034")
    }

    #[test]
    fn finds_the_gallery_object_in_app_router_scripts() {
        let html = r#"<html><body>
            <script>self.__next_f.push([1,"8:[\"$\",\"$L1e\",null,{\"initialManga\":[{\"id\":\"1322034\",\"title\":\"A\",\"pages\":21,\"coverUrl\":\"$undefined\",\"sourceId\":\"1745512\"}]}]\n"])</script>
        </body></html>"#;
        let document = Html::parse_document(html);
        let found = find(&document, &is_gallery).unwrap().unwrap();
        assert_eq!(*found.get("pages").unwrap(), 21);
        assert!(found.get("coverUrl").unwrap().is_null());
    }

    #[test]
    fn finds_the_gallery_object_in_pages_router_data() {
        let html = r#"<html><body><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"manga":{"id":"1322034","sourceId":"1"}}}}</script></body></html>"#;
        let document = Html::parse_document(html);
        let found = find(&document, &is_gallery).unwrap().unwrap();
        assert_eq!(*found.get("sourceId").unwrap(), "1");
    }

    #[test]
    fn missing_gallery_is_none() {
        let html = "<html><body><script>self.__next_f.push([1,\"1:{\\\"a\\\":1}\\n\"])</script></body></html>";
        let document = Html::parse_document(html);
        assert!(find(&document, &is_gallery).unwrap().is_none());
    }
}
