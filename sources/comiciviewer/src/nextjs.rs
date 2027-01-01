use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use regex::Regex;
use scraper::Html;
use serde_json::{Map, Value};

use crate::html::parse_selector;

static NEXT_F_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)self\.__next_f\.push\(\s*(\[.*])\s*\)\s*;?\s*$").ok());

pub(crate) fn extract_nextjs_response(
    content_type: &str,
    body: &str,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<Option<Value>, SourceError> {
    if content_type.contains("text/x-component") {
        Ok(extract_nextjs_rsc(body, predicate))
    } else if content_type.contains("text/html") {
        extract_nextjs_html(body, predicate)
    } else {
        Err(SourceError::Other(format!(
            "Unsupported Content-Type for Next.js extraction: {content_type}"
        )))
    }
}

pub(crate) fn extract_nextjs_rsc(body: &str, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    let payloads = extract_rsc_payloads(body, &mut chunk_cache, &mut model_cache);
    for payload in payloads {
        let resolved = resolve_refs(&payload, &chunk_cache, &model_cache, &HashSet::new());
        if let Some(found) = find_value(&resolved, predicate) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn extract_nextjs_html(
    html: &str,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<Option<Value>, SourceError> {
    let doc = Html::parse_document(html);
    let mut chunk_cache = HashMap::new();
    let mut model_cache = HashMap::new();
    let mut payloads = extract_app_router_payloads(&doc, &mut chunk_cache, &mut model_cache)?;
    if payloads.is_empty() {
        payloads = extract_pages_router_payloads(&doc)?;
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
        Value::Object(map) => {
            for child in map.values() {
                if let Some(found) = find_value(child, predicate) {
                    return Some(found);
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_value(child, predicate) {
                    return Some(found);
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    None
}

fn extract_app_router_payloads(
    doc: &Html,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Result<Vec<Value>, SourceError> {
    let sel = parse_selector("script:not([src])")?;
    let mut stream = Vec::new();
    for script in doc.select(&sel) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(raw) = NEXT_F_REGEX
            .as_ref()
            .and_then(|re| re.captures(&data))
            .and_then(|cap| cap.get(1))
            .map(|m| m.as_str())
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
    Ok(extract_rsc_payloads(&body, chunk_cache, model_cache))
}

fn extract_pages_router_payloads(doc: &Html) -> Result<Vec<Value>, SourceError> {
    let sel = parse_selector("script#__NEXT_DATA__")?;
    let Some(script) = doc.select(&sel).next() else {
        return Ok(Vec::new());
    };
    let data: String = script.text().collect();
    let Ok(root) = serde_json::from_str::<Value>(&data) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    if let Some(page_props) = root.get("props").and_then(|props| props.get("pageProps")) {
        out.push(page_props.clone());
    }
    out.push(root);
    Ok(out)
}

fn extract_rsc_payloads(
    body: &str,
    chunk_cache: &mut HashMap<String, String>,
    model_cache: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let mut results = Vec::new();
    let mut pos = 0;

    while pos < body.len() {
        let Some(rel_colon) = body[pos..].find(':') else {
            break;
        };
        let colon_idx = pos + rel_colon;
        let id = &body[pos..colon_idx];
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            pos = next_char_boundary(body, pos);
            continue;
        }
        pos = colon_idx + 1;
        if pos >= body.len() {
            break;
        }
        if body[pos..].starts_with('T') {
            pos += 1;
            let Some(rel_comma) = body[pos..].find(',') else {
                break;
            };
            let comma_idx = pos + rel_comma;
            let Ok(byte_len) = usize::from_str_radix(&body[pos..comma_idx], 16) else {
                break;
            };
            pos = comma_idx + 1;
            let start = pos;
            let mut bytes = 0;
            for (rel_idx, ch) in body[start..].char_indices() {
                if bytes >= byte_len {
                    pos = start + rel_idx;
                    break;
                }
                bytes += ch.len_utf8();
                pos = start + rel_idx + ch.len_utf8();
            }
            let chunk_content = &body[start..pos];
            chunk_cache.insert(id.to_owned(), chunk_content.to_owned());
            if let Ok(parsed) = serde_json::from_str::<Value>(chunk_content) {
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

fn next_char_boundary(s: &str, pos: usize) -> usize {
    s[pos..]
        .chars()
        .next()
        .map_or(s.len(), |ch| pos + ch.len_utf8())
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
                    return (serde_json::from_str::<Value>(&body[start..next]).ok(), next);
                }
            }
            _ => {}
        }
        if depth == 0 && ch.is_whitespace() {
            let slice_end = start + rel_idx;
            return (
                serde_json::from_str::<Value>(&body[start..slice_end]).ok(),
                next,
            );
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
            for (k, v) in map {
                out.insert(
                    k.clone(),
                    resolve_refs(v, chunk_cache, model_cache, resolving),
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
    let mut chars = rest.chars();
    let tag = chars.next()?;
    let after = chars.as_str();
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
        if let Value::String(s) = &value
            && s.starts_with('$')
        {
            value = resolve_refs(&value, chunk_cache, model_cache, &guard);
        }
        value = walk_ref_segment(&value, segment)?.clone();
    }
    Some(resolve_refs(&value, chunk_cache, model_cache, &guard))
}

fn walk_ref_segment<'a>(value: &'a Value, segment: &str) -> Option<&'a Value> {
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

    #[test]
    fn extracts_rsc_with_lazy_refs_and_binary_chunks() {
        let rsc = concat!(
            "2:T12,Title From Binary!\n",
            "1:[\"$\",\"div\",\"hash-1\",{\"children\":[\"$\",\"img\",null,{\"alt\":\"$2\",\"src\":\"https://img/1.jpg\"}]}]\n",
            "0:{\"className\":\"series-list mode-ranking\",\"children\":[\"$L1\"]}\n"
        );
        let found = extract_nextjs_rsc(rsc, &|el| {
            el.as_object()
                .and_then(|obj| obj.get("className"))
                .and_then(Value::as_str)
                == Some("series-list mode-ranking")
        })
        .unwrap();
        let children = found.get("children").and_then(Value::as_array).unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(
            children.first().unwrap().get(2).unwrap().as_str(),
            Some("hash-1")
        );
        assert_eq!(
            children
                .first()
                .unwrap()
                .get(3)
                .unwrap()
                .get("children")
                .unwrap()
                .get(3)
                .unwrap()
                .get("alt")
                .unwrap()
                .as_str(),
            Some("Title From Binary!")
        );
    }

    #[test]
    fn extracts_html_app_router_payload() {
        let html = r#"<html><body><script>self.__next_f.push([1,"0:{\"className\":\"series-list mode-ranking\",\"children\":[]}\n"])</script></body></html>"#;
        let found = extract_nextjs_response("text/html; charset=utf-8", html, &|el| {
            el.as_object()
                .and_then(|obj| obj.get("className"))
                .and_then(Value::as_str)
                == Some("series-list mode-ranking")
        })
        .unwrap();
        assert!(found.is_some());
    }

    #[test]
    fn rejects_unsupported_content_type() {
        let err = extract_nextjs_response("application/json", "{}", &|_| true).unwrap_err();
        assert!(err.to_string().contains("Unsupported Content-Type"));
    }
}
