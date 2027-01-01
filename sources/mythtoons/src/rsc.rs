use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;
use regex::Regex;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

static PUSH_RE: std::sync::LazyLock<Option<Regex>> = std::sync::LazyLock::new(|| {
    Regex::new(r"(?s)self\.__next_f\.push\(\s*(\[.*\])\s*\)\s*;?\s*$").ok()
});

pub(crate) struct Rsc {
    chunks: HashMap<String, String>,
    models: HashMap<String, Value>,
}

impl Rsc {
    fn parse(body: &str) -> (Self, Vec<Value>) {
        let mut rsc = Self {
            chunks: HashMap::new(),
            models: HashMap::new(),
        };
        let mut payloads = Vec::new();
        let bytes = body.as_bytes();
        let mut pos = 0;
        while pos < bytes.len() {
            let Some(offset) = bytes
                .get(pos..)
                .and_then(|rest| rest.iter().position(|byte| *byte == b':'))
            else {
                break;
            };
            let colon = pos + offset;
            let Some(id) = bytes.get(pos..colon) else {
                break;
            };
            if id.is_empty() || !id.iter().all(u8::is_ascii_hexdigit) {
                pos += 1;
                continue;
            }
            let id = String::from_utf8_lossy(id).into_owned();
            pos = colon + 1;
            if pos >= bytes.len() {
                break;
            }
            if bytes.get(pos) == Some(&b'T') {
                match binary_chunk(body, pos + 1) {
                    Some((content, end)) => {
                        if let Ok(value) = serde_json::from_str::<Value>(content) {
                            payloads.push(value);
                        }
                        rsc.chunks.insert(id, content.to_owned());
                        pos = end;
                    }
                    None => break,
                }
            } else {
                match json_at(body, pos) {
                    Some((value, end)) => {
                        payloads.push(value.clone());
                        rsc.models.insert(id, value);
                        pos = end;
                    }
                    None => pos += 1,
                }
            }
        }
        (rsc, payloads)
    }

    fn resolve(&self, element: &Value, resolving: &BTreeSet<String>) -> Value {
        match element {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, value)| (key.clone(), self.resolve(value, resolving)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.resolve(item, resolving))
                    .collect(),
            ),
            Value::String(text) => self.resolve_string(text, element, resolving),
            other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other.clone(),
        }
    }

    fn resolve_string(&self, text: &str, original: &Value, resolving: &BTreeSet<String>) -> Value {
        if !text.starts_with('$') || text.len() < 2 {
            return original.clone();
        }
        if text == "$undefined" {
            return Value::Null;
        }
        if matches!(text, "$Infinity" | "$-Infinity" | "$NaN" | "$-0") {
            return Value::String(text[1..].to_owned());
        }
        let rest = &text[1..];
        let Some(flag) = rest.chars().next() else {
            return original.clone();
        };
        match flag {
            '$' => Value::String(rest.to_owned()),
            'D' | 'n' => Value::String(rest[1..].to_owned()),
            'Q' => self
                .resolve_map_ref(&rest[1..], resolving)
                .unwrap_or_else(|| original.clone()),
            'W' => self
                .resolve_set_ref(&rest[1..], resolving)
                .unwrap_or_else(|| original.clone()),
            'L' | '@' => self
                .resolve_model_ref(&rest[1..], resolving)
                .unwrap_or_else(|| original.clone()),
            _ => self
                .resolve_model_ref(rest, resolving)
                .unwrap_or_else(|| original.clone()),
        }
    }

    fn resolve_model_ref(&self, reference: &str, resolving: &BTreeSet<String>) -> Option<Value> {
        let mut segments = reference.split(':');
        let id = segments.next()?;
        let path: Vec<&str> = segments.collect();
        if path.is_empty()
            && let Some(chunk) = self.chunks.get(id)
        {
            return Some(Value::String(chunk.clone()));
        }
        if resolving.contains(id) {
            return None;
        }
        let mut guard = resolving.clone();
        guard.insert(id.to_owned());
        let mut value = self.models.get(id)?.clone();
        for segment in path {
            if matches!(&value, Value::String(text) if text.starts_with('$')) {
                let current = value.clone();
                value = self.resolve(&current, &guard);
            }
            value = walk(&value, segment)?;
        }
        Some(self.resolve(&value, &guard))
    }

    fn resolve_map_ref(&self, id: &str, resolving: &BTreeSet<String>) -> Option<Value> {
        if resolving.contains(id) {
            return None;
        }
        let entries = self.models.get(id)?.clone();
        if !entries.is_array() {
            return None;
        }
        let mut guard = resolving.clone();
        guard.insert(id.to_owned());
        let resolved = self.resolve(&entries, &guard);
        let pairs = resolved.as_array()?;
        let mut map = Map::new();
        for pair in pairs {
            if let Value::Array(items) = pair
                && let [key_value, map_value] = items.as_slice()
            {
                let key = match &key_value {
                    Value::String(key) => key.clone(),
                    other @ (Value::Null
                    | Value::Bool(_)
                    | Value::Number(_)
                    | Value::Array(_)
                    | Value::Object(_)) => other.to_string(),
                };
                map.insert(key, map_value.clone());
            }
        }
        Some(Value::Object(map))
    }

    fn resolve_set_ref(&self, id: &str, resolving: &BTreeSet<String>) -> Option<Value> {
        if resolving.contains(id) {
            return None;
        }
        let values = self.models.get(id)?.clone();
        if !values.is_array() {
            return None;
        }
        let mut guard = resolving.clone();
        guard.insert(id.to_owned());
        Some(self.resolve(&values, &guard))
    }
}

fn binary_chunk(body: &str, start: usize) -> Option<(&str, usize)> {
    let rest = &body[start..];
    let comma = rest.find(',')?;
    let byte_len = usize::try_from(u32::from_str_radix(&rest[..comma], 16).ok()?).ok()?;
    let content_start = start + comma + 1;
    let mut counted = 0;
    let mut end = content_start;
    for (offset, character) in body[content_start..].char_indices() {
        if counted >= byte_len {
            break;
        }
        counted += character.len_utf8();
        end = content_start + offset + character.len_utf8();
    }
    Some((&body[content_start..end], end))
}

fn json_at(body: &str, start: usize) -> Option<(Value, usize)> {
    let mut stream = serde_json::Deserializer::from_str(&body[start..]).into_iter::<Value>();
    let value = stream.next()?.ok()?;
    Some((value, start + stream.byte_offset()))
}

fn walk(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) => {
            let element = items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$");
            let index = match segment {
                "type" if element => Some(1),
                "key" if element => Some(2),
                "props" if element => Some(3),
                other => usize::try_from(other.parse::<i64>().ok()?).ok(),
            };
            index.and_then(|index| items.get(index).cloned())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn find_value<'a>(value: &'a Value, predicate: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if !value.is_object() && !value.is_array() {
        return None;
    }
    if predicate(value) {
        return Some(value);
    }
    let children: Vec<&Value> = match value {
        Value::Object(map) => map.values().collect(),
        Value::Array(items) => items.iter().collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    };
    children
        .into_iter()
        .find_map(|child| find_value(child, predicate))
}

pub(crate) fn app_router_stream(doc: &Html) -> String {
    let mut stream = String::new();
    let Ok(script_sel) = Selector::parse("script:not([src])") else {
        return stream;
    };
    for script in doc.select(&script_sel) {
        let data: String = script.text().collect();
        if !data.contains("self.__next_f.push") {
            continue;
        }
        let Some(captures) = PUSH_RE.as_ref().and_then(|re| re.captures(&data)) else {
            continue;
        };
        let Some(raw) = captures.get(1) else {
            continue;
        };
        let Ok(push) = serde_json::from_str::<Value>(raw.as_str()) else {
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
            1 => stream.push_str(content),
            3 => {
                if let Ok(bytes) = STANDARD.decode(content) {
                    stream.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
            _ => {}
        }
    }
    stream
}

fn extract_body<T: DeserializeOwned>(
    body: &str,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<T, SourceError> {
    let (rsc, payloads) = Rsc::parse(body);
    let root = BTreeSet::new();
    for payload in &payloads {
        let resolved = rsc.resolve(payload, &root);
        if let Some(found) = find_value(&resolved, predicate) {
            return serde_json::from_value(found.clone())
                .map_err(|error| SourceError::Other(error.to_string()));
        }
    }
    Err(SourceError::Other("Next.js payload not found".to_owned()))
}

pub(crate) fn extract_document<T: DeserializeOwned>(
    doc: &Html,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<T, SourceError> {
    extract_body(&app_router_stream(doc), predicate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn joins_the_inline_pushes_before_parsing() {
        let html = concat!(
            "<html><body>",
            r#"<script>self.__next_f.push([1,"0:{\"a\":\"$L1\"}\n"])</script>"#,
            r#"<script>self.__next_f.push([1,"1:{\"dataRead\":{\"pages\":[\"p1\"]}}"])</script>"#,
            "</body></html>",
        );
        let found: Value = extract_document(&page(html), &|value| value.get("dataRead").is_some())
            .expect("payload");
        assert_eq!(
            *found
                .get("dataRead")
                .unwrap()
                .get("pages")
                .unwrap()
                .get(0)
                .unwrap(),
            Value::from("p1")
        );
    }

    #[test]
    fn decodes_base64_pushes() {
        let html = concat!(
            "<html><body>",
            r#"<script>self.__next_f.push([3,"MTp7ImRhdGFEZXRhaWxzIjp7fX0="])</script>"#,
            "</body></html>",
        );
        let found: Value =
            extract_document(&page(html), &|value| value.get("dataDetails").is_some())
                .expect("payload");
        assert!(found.get("dataDetails").unwrap().is_object());
    }

    #[test]
    fn skips_scripts_without_a_push_and_reports_missing_payloads() {
        let html = "<html><body><script>var x = 1;</script></body></html>";
        let error =
            extract_document::<Value>(&page(html), &|value| value.get("dataRead").is_some())
                .expect_err("missing");
        assert!(error.to_string().contains("payload not found"));
    }
}
