use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

pub(crate) fn find_json(body: &str, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    let mut chunks = HashMap::new();
    let mut models = HashMap::new();
    let payloads = parse_payloads(body, &mut chunks, &mut models);
    payloads.into_iter().find_map(|payload| {
        let resolved = resolve(&payload, &chunks, &models, &HashSet::new());
        find_value(&resolved, predicate)
    })
}

fn parse_payloads(
    body: &str,
    chunks: &mut HashMap<String, String>,
    models: &mut HashMap<String, Value>,
) -> Vec<Value> {
    let mut results = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let Some(colon) = body
            .as_bytes()
            .get(pos..)
            .and_then(|rest| rest.iter().position(|byte| *byte == b':'))
        else {
            break;
        };
        let colon = pos + colon;
        let id = &body[pos..colon];
        if id.is_empty() || !id.chars().all(|character| character.is_ascii_hexdigit()) {
            pos = advance(body, pos);
            continue;
        }
        pos = colon + 1;
        if pos >= body.len() {
            break;
        }
        if body.as_bytes().get(pos) == Some(&b'T') {
            pos += 1;
            let Some(comma) = body
                .as_bytes()
                .get(pos..)
                .and_then(|rest| rest.iter().position(|byte| *byte == b','))
            else {
                break;
            };
            let comma = pos + comma;
            let Ok(length) = usize::from_str_radix(&body[pos..comma], 16) else {
                break;
            };
            let (content, end) = take_utf8_bytes(body, comma + 1, length);
            chunks.insert(id.to_owned(), content.to_owned());
            if let Ok(value) = serde_json::from_str(content) {
                results.push(value);
            }
            pos = end;
        } else {
            let (value, end) = parse_json_at(body, pos);
            if let Some(value) = value {
                models.insert(id.to_owned(), value.clone());
                results.push(value);
            }
            pos = end;
        }
    }
    results
}

fn advance(body: &str, pos: usize) -> usize {
    pos + body[pos..].chars().next().map_or(1, char::len_utf8)
}

fn take_utf8_bytes(body: &str, start: usize, byte_length: usize) -> (&str, usize) {
    let mut end = start;
    let mut bytes = 0;
    while end < body.len() && bytes < byte_length {
        bytes += body[end..].chars().next().map_or(1, char::len_utf8);
        end = advance(body, end);
    }
    (&body[start..end], end)
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    if start >= body.len() {
        return (None, start);
    }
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
                    return (serde_json::from_str(&body[start..index]).ok(), index);
                }
            }
            _ => {}
        }
        if depth == 0 && matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C) {
            return (serde_json::from_str(&body[start..index - 1]).ok(), index);
        }
    }
    (None, index)
}

fn resolve(
    value: &Value,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), resolve(value, chunks, models, resolving)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| resolve(item, chunks, models, resolving))
                .collect(),
        ),
        Value::String(text) => resolve_string(text, chunks, models, resolving),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other.clone(),
    }
}

fn resolve_string(
    text: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Value {
    let Some(rest) = text.strip_prefix('$').filter(|rest| !rest.is_empty()) else {
        return Value::String(text.to_owned());
    };
    match rest {
        "undefined" => Value::Null,
        "Infinity" | "-Infinity" | "NaN" | "-0" => Value::String(rest.to_owned()),
        _ => {
            let mut characters = rest.chars();
            let resolved = match characters.next() {
                Some('$') => Some(Value::String(rest.to_owned())),
                Some('D' | 'n') => Some(Value::String(characters.as_str().to_owned())),
                Some('Q') => resolve_map_ref(characters.as_str(), chunks, models, resolving),
                Some('W') => resolve_set_ref(characters.as_str(), chunks, models, resolving),
                Some('L' | '@') => {
                    resolve_model_ref(characters.as_str(), chunks, models, resolving)
                }
                _ => resolve_model_ref(rest, chunks, models, resolving),
            };
            resolved.unwrap_or_else(|| Value::String(text.to_owned()))
        }
    }
}

fn resolve_model_ref(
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
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let mut value = models.get(id)?.clone();
    for segment in segments.iter().skip(1) {
        if let Value::String(text) = &value
            && text.starts_with('$')
        {
            value = resolve_string(text, chunks, models, &guard);
        }
        value = walk_segment(&value, segment)?;
    }
    Some(resolve(&value, chunks, models, &guard))
}

fn walk_segment(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) => {
            let element = items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$");
            if element {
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

fn resolve_map_ref(
    id: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let entries = models.get(id)?;
    if !entries.is_array() {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    let Value::Array(pairs) = resolve(entries, chunks, models, &guard) else {
        return None;
    };
    let mut map = Map::new();
    for pair in pairs {
        let Value::Array(entry) = pair else { continue };
        let [key, value] = entry.as_slice() else {
            continue;
        };
        let key = key.as_str().map_or_else(|| key.to_string(), str::to_owned);
        map.insert(key, value.clone());
    }
    Some(Value::Object(map))
}

fn resolve_set_ref(
    id: &str,
    chunks: &HashMap<String, String>,
    models: &HashMap<String, Value>,
    resolving: &HashSet<String>,
) -> Option<Value> {
    if resolving.contains(id) {
        return None;
    }
    let values = models.get(id)?;
    if !values.is_array() {
        return None;
    }
    let mut guard = resolving.clone();
    guard.insert(id.to_owned());
    Some(resolve(values, chunks, models, &guard))
}

fn find_value(payload: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if !payload.is_object() && !payload.is_array() {
        return None;
    }
    if predicate(payload) {
        return Some(payload.clone());
    }
    match payload {
        Value::Object(map) => map.values().find_map(|value| find_value(value, predicate)),
        Value::Array(items) => items.iter().find_map(|item| find_value(item, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_key(key: &'static str) -> impl Fn(&Value) -> bool {
        move |value| value.get(key).is_some()
    }

    #[test]
    fn finds_the_first_object_with_the_required_key() {
        let body =
            "1:\"$Sreact.fragment\"\n8:[\"$\",\"$L14\",null,{\"series\":[{\"id\":\"a\"}]}]\n";
        let found = find_json(body, &has_key("series")).unwrap();
        assert_eq!(
            *found
                .get("series")
                .unwrap()
                .get(0)
                .unwrap()
                .get("id")
                .unwrap(),
            "a"
        );
    }

    #[test]
    fn resolves_undefined_and_references() {
        let body = "8:{\"manhwa\":{\"id\":\"a\",\"banner\":\"$undefined\",\"name\":\"$L9\"}}\n9:\"seen\"\n";
        let found = find_json(body, &has_key("manhwa")).unwrap();
        assert!(
            found
                .get("manhwa")
                .unwrap()
                .get("banner")
                .unwrap()
                .is_null()
        );
        assert_eq!(*found.get("manhwa").unwrap().get("name").unwrap(), "seen");
    }

    #[test]
    fn escapes_dollar_and_strips_date_and_bigint_markers() {
        let body = "1:{\"a\":\"$$x\",\"b\":\"$D2026-01-01T00:00:00Z\",\"c\":\"$n12\"}";
        let found = find_json(body, &has_key("a")).unwrap();
        assert_eq!(*found.get("a").unwrap(), "$x");
        assert_eq!(*found.get("b").unwrap(), "2026-01-01T00:00:00Z");
        assert_eq!(*found.get("c").unwrap(), "12");
    }

    #[test]
    fn missing_key_is_none() {
        assert!(find_json("1:{\"a\":1}", &has_key("series")).is_none());
    }
}
