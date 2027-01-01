use std::collections::{BTreeSet, HashMap};

use ext_common::api::SourceError;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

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

pub(crate) fn extract<T: DeserializeOwned>(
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

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_predicate(value: &Value) -> bool {
        value.is_object() && value.get("series").is_some() && value.get("chapters").is_some()
    }

    #[test]
    fn resolves_lazy_references_into_the_matched_payload() {
        let body = concat!(
            "2:I[\"abc\",[],\"Shell\",1]\n",
            ":HL[\"/assets/index.css\",\"style\"]\n",
            "0:{\"page\":\"$L1\",\"other\":\"$undefined\"}\n",
            "1:{\"series\":[{\"slug\":\"one\"}],\"chapters\":[{\"id\":\"one:c1\"}]}\n",
        );
        let catalog: Value = extract(body, &catalog_predicate).expect("catalog");
        assert_eq!(
            *catalog
                .get("series")
                .unwrap()
                .get(0)
                .unwrap()
                .get("slug")
                .unwrap(),
            Value::from("one")
        );
        assert_eq!(
            *catalog
                .get("chapters")
                .unwrap()
                .get(0)
                .unwrap()
                .get("id")
                .unwrap(),
            Value::from("one:c1")
        );
    }

    #[test]
    fn keeps_escaped_strings_and_resolves_outlined_models() {
        let body = "0:{\"price\":\"$$\",\"map\":\"$Q2\",\"set\":\"$W3\"}\n2:[[\"a\",1],[\"b\",\"$L3\"]]\n3:[7,8]\n";
        let resolved = {
            let (rsc, payloads) = Rsc::parse(body);
            rsc.resolve(payloads.first().unwrap(), &BTreeSet::new())
        };
        assert_eq!(*resolved.get("price").unwrap(), Value::from("$"));
        assert_eq!(
            *resolved.get("map").unwrap().get("b").unwrap(),
            serde_json::json!([7, 8])
        );
        assert_eq!(*resolved.get("set").unwrap(), serde_json::json!([7, 8]));
    }

    #[test]
    fn walks_react_element_tuples() {
        let body = "0:\"$1:props\"\n1:[\"$\",\"div\",null,{\"children\":\"hi\"}]\n";
        let (rsc, payloads) = Rsc::parse(body);
        let resolved = rsc.resolve(payloads.first().unwrap(), &BTreeSet::new());
        assert_eq!(*resolved.get("children").unwrap(), Value::from("hi"));
    }

    #[test]
    fn reports_missing_payloads() {
        let error = extract::<Value>("0:{\"a\":1}\n", &catalog_predicate).expect_err("missing");
        assert!(error.to_string().contains("payload not found"));
    }
}
