use std::collections::HashMap;

use scraper::{Html, Selector};
use serde_json::{Map, Value};

const PUSH_MARKER: &str = "self.__next_f.push(";
const MAX_REF_DEPTH: usize = 64;

#[derive(Default)]
pub(crate) struct Payloads {
    rows: Vec<Value>,
    models: HashMap<String, Value>,
    chunks: HashMap<String, String>,
}

fn push_payload(data: &str) -> Option<(u64, String)> {
    let start = data.rfind(PUSH_MARKER)? + PUSH_MARKER.len();
    let rest = &data[start..];
    let open = rest.find('[')?;
    let (value, _) = json_at(rest, open)?;
    let array = value.as_array()?;
    let kind = array.first()?.as_u64()?;
    let content = array.get(1)?.as_str()?.to_owned();
    Some((kind, content))
}

fn collect_stream(doc: &Html) -> String {
    let Ok(selector) = Selector::parse("script:not([src])") else {
        return String::new();
    };
    let mut stream = String::new();
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        if !data.contains(PUSH_MARKER) {
            continue;
        }
        if let Some((1, content)) = push_payload(&data) {
            stream.push_str(&content);
        }
    }
    stream
}

fn json_at(stream: &str, start: usize) -> Option<(Value, usize)> {
    let bytes = stream.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut index = start;
    while index < bytes.len() {
        let byte = *bytes.get(index)?;
        index += 1;
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            match byte {
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let value = serde_json::from_str(&stream[start..index]).ok()?;
                    return Some((value, index));
                }
            }
            _ => {}
        }
    }
    None
}

fn skip_binary_chunk(stream: &str, start: usize) -> usize {
    let rest = &stream[start + 1..];
    let Some(comma) = rest.find(',') else {
        return stream.len();
    };
    let Ok(byte_len) = usize::from_str_radix(&rest[..comma], 16) else {
        return stream.len();
    };
    let content_start = start + 1 + comma + 1;
    let mut consumed = 0usize;
    for (offset, ch) in stream[content_start..].char_indices() {
        if consumed >= byte_len {
            return content_start + offset;
        }
        consumed += ch.len_utf8();
    }
    stream.len()
}

#[must_use]
pub(crate) fn from_html(doc: &Html) -> Payloads {
    parse(&collect_stream(doc))
}

#[cfg(test)]
#[must_use]
pub(crate) fn from_rsc(body: &str) -> Payloads {
    parse(body)
}

fn parse(stream: &str) -> Payloads {
    let mut payloads = Payloads::default();
    let bytes = stream.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(colon) = stream[pos..].find(':') else {
            break;
        };
        let id_end = pos + colon;
        let id = &stream[pos..id_end];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            pos += 1;
            continue;
        }
        pos = id_end + 1;
        if pos >= bytes.len() {
            break;
        }
        if bytes.get(pos) == Some(&b'T') {
            pos = skip_binary_chunk(stream, pos);
            continue;
        }
        match json_at(stream, pos) {
            Some((value, end)) => {
                payloads.models.insert(id.to_owned(), value.clone());
                payloads.rows.push(value);
                pos = end;
            }
            None => pos += 1,
        }
    }
    payloads
}

impl Payloads {
    #[must_use]
    pub(crate) fn find(&self, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
        for row in &self.rows {
            let resolved = self.resolve(row, 0);
            if let Some(found) = find_in(&resolved, predicate) {
                return Some(found);
            }
        }
        None
    }

    fn resolve(&self, value: &Value, depth: usize) -> Value {
        if depth > MAX_REF_DEPTH {
            return value.clone();
        }
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), self.resolve(item, depth + 1)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.resolve(item, depth + 1))
                    .collect(),
            ),
            Value::String(text) if text.starts_with('$') && text.len() >= 2 => self
                .resolve_ref(text, depth)
                .unwrap_or_else(|| value.clone()),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
        }
    }

    fn resolve_ref(&self, text: &str, depth: usize) -> Option<Value> {
        let rest = &text[1..];
        match rest.chars().next()? {
            '$' | 'D' | 'n' => Some(Value::String(rest[1..].to_owned())),
            'u' if rest == "undefined" => Some(Value::Null),
            'I' | '-' if rest == "Infinity" || rest == "-Infinity" || rest == "0" => {
                Some(Value::String(rest.to_owned()))
            }
            'N' if rest == "NaN" => Some(Value::String(rest.to_owned())),
            'Q' => self.resolve_map(&rest[1..], depth),
            'W' => self.resolve_set(&rest[1..], depth),
            'L' | '@' => self.resolve_model(&rest[1..], depth),
            _ => self
                .chunks
                .get(rest)
                .map(|chunk| Value::String(chunk.clone()))
                .or_else(|| self.resolve_model(rest, depth)),
        }
    }

    fn resolve_map(&self, id: &str, depth: usize) -> Option<Value> {
        let entries = self.models.get(id)?.as_array()?;
        let mut map = Map::new();
        for entry in entries {
            let pair = entry.as_array()?;
            if pair.len() != 2 {
                continue;
            }
            let key = pair.first()?.as_str()?.to_owned();
            map.insert(key, self.resolve(pair.get(1)?, depth + 1));
        }
        Some(Value::Object(map))
    }

    fn resolve_set(&self, id: &str, depth: usize) -> Option<Value> {
        let values = self.models.get(id)?.as_array()?;
        Some(Value::Array(
            values
                .iter()
                .map(|item| self.resolve(item, depth + 1))
                .collect(),
        ))
    }

    fn resolve_model(&self, reference: &str, depth: usize) -> Option<Value> {
        let mut segments = reference.split(':');
        let id = segments.next()?;
        let mut value = self.models.get(id)?.clone();
        for segment in segments {
            value = match &value {
                Value::Object(map) => map.get(segment)?.clone(),
                Value::Array(items) if is_element_tuple(items) => match segment {
                    "type" => items.get(1)?.clone(),
                    "key" => items.get(2)?.clone(),
                    "props" => items.get(3)?.clone(),
                    _ => segment
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| items.get(index).cloned())?,
                },
                Value::Array(items) => segment
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get(index).cloned())?,
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return None,
            };
        }
        Some(self.resolve(&value, depth + 1))
    }
}

fn is_element_tuple(items: &[Value]) -> bool {
    items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$")
}

fn find_in(value: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    match value {
        Value::Object(map) => {
            if predicate(value) {
                return Some(value.clone());
            }
            map.values().find_map(|item| find_in(item, predicate))
        }
        Value::Array(items) => {
            if predicate(value) {
                return Some(value.clone());
            }
            items.iter().find_map(|item| find_in(item, predicate))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_rows_and_outlined_models() {
        let body = "0:{\"a\":\"$1\",\"b\":2}\n1:{\"nested\":[\"hello\"]}\n";
        let payloads = from_rsc(body);
        let found = payloads
            .find(&|value| value.get("a").is_some())
            .and_then(|value| value.get("a").cloned());
        assert_eq!(found, Some(serde_json::json!({"nested": ["hello"]})));
    }

    #[test]
    fn ignores_binary_chunks() {
        let body = "0:T4,abcd\n1:{\"k\":1}\n";
        let payloads = from_rsc(body);
        assert!(payloads.find(&|value| value.get("k").is_some()).is_some());
    }

    #[test]
    fn strips_the_dollar_markers() {
        let payloads = from_rsc("0:{\"d\":\"$D2026-01-02T03:04:05Z\",\"u\":\"$undefined\"}\n");
        let found = payloads.find(&|value| value.get("d").is_some());
        let object = found.and_then(|value| value.as_object().cloned());
        let object = object.unwrap_or_default();
        assert_eq!(
            object.get("d"),
            Some(&Value::String("2026-01-02T03:04:05Z".to_owned()))
        );
        assert_eq!(object.get("u"), Some(&Value::Null));
    }
}
