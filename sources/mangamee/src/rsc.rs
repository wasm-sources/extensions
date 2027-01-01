use std::collections::HashMap;

use serde_json::Value;

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    let bytes = body.as_bytes();
    let mut depth = 0_i64;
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
        if depth == 0 && byte.is_ascii_whitespace() {
            return (serde_json::from_str(&body[start..index - 1]).ok(), index);
        }
    }
    (None, index)
}

fn chunk_content(body: &str, start: usize) -> Option<(String, usize)> {
    let bytes = body.as_bytes();
    let comma = body[start..].find(',')? + start;
    let length = usize::from_str_radix(&body[start..comma], 16).ok()?;
    let mut index = comma + 1;
    let content_start = index;
    let mut counted = 0;
    while index < bytes.len() && counted < length {
        counted += utf8_len(*bytes.get(index)?);
        index += 1;
    }
    Some((body[content_start..index].to_owned(), index))
}

fn utf8_len(byte: u8) -> usize {
    if byte < 0x80 {
        1
    } else if byte < 0xE0 {
        2
    } else if byte < 0xF0 {
        3
    } else {
        4
    }
}

pub(crate) fn parse(body: &str, models: &mut HashMap<String, Value>) -> Vec<Value> {
    let mut payloads = Vec::new();
    let mut pos = 0_usize;
    while pos < body.len() {
        let Some(colon) = body[pos..].find(':').map(|offset| offset + pos) else {
            break;
        };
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
            let Some((content, end)) = chunk_content(body, pos + 1) else {
                break;
            };
            if let Ok(value) = serde_json::from_str(&content) {
                payloads.push(value);
            }
            pos = end;
        } else {
            let (value, end) = parse_json_at(body, pos);
            if let Some(value) = value {
                if let Ok(clone) = serde_json::from_str::<Value>(&body[pos..end]) {
                    models.insert(id.to_owned(), clone);
                }
                payloads.push(value);
            }
            pos = end;
        }
    }
    payloads
}

pub(crate) fn deserialize<T: for<'de> serde::Deserialize<'de>>(body: &str, key: &str) -> Option<T> {
    let mut models = HashMap::new();
    for payload in parse(body, &mut models) {
        if let Some(found) = find_with_key(&payload, key)
            && let Ok(value) = serde_json::from_value(found)
        {
            return Some(value);
        }
    }
    None
}

fn find_with_key(value: &Value, key: &str) -> Option<Value> {
    match value {
        Value::Object(map) => {
            if map.contains_key(key) {
                return Some(value.clone());
            }
            for child in map.values() {
                if let Some(found) = find_with_key(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_with_key(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_object_carrying_a_key() {
        let body = "1:\"a\"\n2:[\"$\",\"x\",null,{\"all\":{\"rankingList\":[]}}]\n";
        let mut models = HashMap::new();
        let payloads = parse(body, &mut models);
        assert_eq!(payloads.len(), 2);
        assert!(models.contains_key("2"));
        let found: Value = serde_json::from_str("{\"all\":{\"rankingList\":[]}}").unwrap();
        assert_eq!(*payloads.get(1).unwrap().get(3).unwrap(), found);
        assert!(find_with_key(payloads.get(1).unwrap(), "all").is_some());
    }

    #[test]
    fn missing_keys_return_none() {
        let body = "1:\"a\"\n";
        let found: Option<Value> = deserialize(body, "all");
        assert!(found.is_none());
    }
}
