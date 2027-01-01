use std::collections::HashMap;

use ext_common::api::SourceError;
use serde_json::{Map, Value};

const MAX_DEPTH: usize = 512;

pub(crate) fn root_data(stream: &Value) -> Result<Value, SourceError> {
    let entries = stream
        .as_array()
        .ok_or_else(|| other("turbo stream is not a JSON array"))?;
    let mut decoder = Decoder {
        stream: entries,
        memo: HashMap::new(),
    };
    let root = decoder.decode(0, 0)?;
    let last = root
        .as_object()
        .and_then(|object| object.values().next_back())
        .ok_or_else(|| other("turbo stream root is not an object"))?;
    last.as_object()
        .and_then(|object| object.get("data"))
        .cloned()
        .ok_or_else(|| other("turbo stream has no data"))
}

struct Decoder<'a> {
    stream: &'a [Value],
    memo: HashMap<usize, Value>,
}

impl Decoder<'_> {
    fn decode(&mut self, index: i64, depth: usize) -> Result<Value, SourceError> {
        if index < 0 {
            return Ok(Value::Null);
        }
        let position = usize::try_from(index).map_err(|_error| other("negative turbo index"))?;
        if let Some(value) = self.memo.get(&position) {
            return Ok(value.clone());
        }
        if depth > MAX_DEPTH {
            return Err(other("turbo stream nests too deeply"));
        }
        let stream = self.stream;
        let entry = stream
            .get(position)
            .ok_or_else(|| other(format!("turbo index {position} is out of range")))?;
        let value = match entry {
            Value::Array(items) => {
                let mut decoded = Vec::with_capacity(items.len());
                for item in items {
                    decoded.push(self.decode(index_of(item)?, depth + 1)?);
                }
                Value::Array(decoded)
            }
            Value::Object(pairs) => {
                let mut decoded = Map::new();
                for (key, item) in pairs {
                    let name = text_of(&stream_entry(stream, key_index(key)?)?)?;
                    decoded.insert(name, self.decode(index_of(item)?, depth + 1)?);
                }
                Value::Object(decoded)
            }
            primitive @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
                primitive.clone()
            }
        };
        self.memo.insert(position, value.clone());
        Ok(value)
    }
}

fn key_index(key: &str) -> Result<i64, SourceError> {
    key.get(1..)
        .and_then(|digits| digits.parse::<i64>().ok())
        .ok_or_else(|| other(format!("turbo key {key} is not an index")))
}

fn stream_entry(stream: &[Value], index: i64) -> Result<Value, SourceError> {
    usize::try_from(index)
        .ok()
        .and_then(|position| stream.get(position))
        .cloned()
        .ok_or_else(|| other(format!("turbo index {index} is out of range")))
}

fn index_of(value: &Value) -> Result<i64, SourceError> {
    let parsed = match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse::<i64>().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    };
    parsed.ok_or_else(|| other(format!("turbo value {value} is not an index")))
}

fn text_of(value: &Value) -> Result<String, SourceError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null => Ok("null".to_owned()),
        Value::Array(_) | Value::Object(_) => Err(other("turbo key is not a primitive")),
    }
}

fn other(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn decodes_the_last_route_data() {
        let stream = json!([
            {"_1": 2},
            "root",
            {"_3": 4},
            "data",
            {"_5": 6},
            "count",
            3
        ]);
        let data = root_data(&stream).expect("data");
        assert_eq!(data, json!({"count": 3}));
    }

    #[test]
    fn a_redirect_marker_is_not_an_index() {
        let stream = json!([["SingleFetchRedirect", 1], {"_2": 3}, "redirect", "/series"]);
        assert!(root_data(&stream).is_err());
    }
}
