use ext_common::api::SourceError;
use serde_json::{Map, Value};

const MAX_DEPTH: usize = 512;

pub(crate) fn route_data(body: &[u8], route: &str) -> Result<Value, SourceError> {
    let text = String::from_utf8_lossy(body);
    let first_line = text.lines().next().unwrap_or_default();
    let flat: Value =
        serde_json::from_str(first_line).map_err(|error| SourceError::Other(error.to_string()))?;
    let entries = flat
        .as_array()
        .ok_or_else(|| other("turbo stream is not a JSON array"))?;
    let mut decoder = Decoder {
        flat: entries,
        cache: vec![None; entries.len()],
    };
    let root = decoder.resolve(0, 0)?;
    root.as_object()
        .and_then(|object| object.get(route))
        .and_then(Value::as_object)
        .and_then(|route_object| route_object.get("data"))
        .cloned()
        .ok_or_else(|| other(format!("turbo stream has no data for {route}")))
}

struct Decoder<'a> {
    flat: &'a [Value],
    cache: Vec<Option<Value>>,
}

impl Decoder<'_> {
    fn resolve(&mut self, index: i64, depth: usize) -> Result<Value, SourceError> {
        if index < 0 {
            return Ok(Value::Null);
        }
        let position = usize::try_from(index).map_err(|_error| other("negative turbo index"))?;
        if let Some(Some(value)) = self.cache.get(position) {
            return Ok(value.clone());
        }
        if depth > MAX_DEPTH {
            return Err(other("turbo stream nests too deeply"));
        }
        let flat = self.flat;
        let entry = flat
            .get(position)
            .ok_or_else(|| other(format!("turbo index {position} is out of range")))?;
        let value = match entry {
            Value::Array(items) => self.resolve_array(items, depth)?,
            Value::Object(pairs) => {
                let mut decoded = Map::new();
                for (key, item) in pairs {
                    let name = key_name(flat, key)?;
                    decoded.insert(name, self.resolve(index_of(item)?, depth + 1)?);
                }
                Value::Object(decoded)
            }
            primitive @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
                primitive.clone()
            }
        };
        if let Some(slot) = self.cache.get_mut(position) {
            *slot = Some(value.clone());
        }
        Ok(value)
    }

    fn resolve_array(&mut self, items: &[Value], depth: usize) -> Result<Value, SourceError> {
        match items.first() {
            Some(Value::String(tag)) if tag == "D" => items
                .get(1)
                .cloned()
                .ok_or_else(|| other("turbo date without a value")),
            Some(Value::String(_)) => Ok(Value::Null),
            _ => {
                let mut decoded = Vec::with_capacity(items.len());
                for item in items {
                    decoded.push(self.resolve(index_of(item)?, depth + 1)?);
                }
                Ok(Value::Array(decoded))
            }
        }
    }
}

fn key_name(flat: &[Value], key: &str) -> Result<String, SourceError> {
    let index = key
        .strip_prefix('_')
        .unwrap_or(key)
        .parse::<i64>()
        .ok()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| other(format!("turbo key {key} is not an index")))?;
    let entry = flat
        .get(index)
        .ok_or_else(|| other(format!("turbo key index {index} is out of range")))?;
    text_of(entry)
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
    fn dates_are_plain_millis_and_class_instances_are_null() {
        let body = br#"[{"_1":2},"routes/x",{"_3":4},"data",{"_5":7,"_6":8},"at","when",["D",1700000000000],["ObjectId",9]]"#;
        let data = route_data(body, "routes/x").expect("data");
        assert_eq!(data, json!({"at": 1_700_000_000_000_i64, "when": null}));
    }

    #[test]
    fn plain_arrays_resolve_their_indices() {
        let body = br#"[{"_1":2},"routes/x",{"_3":4},"data",{"_5":6},"items",[7],"x"]"#;
        assert_eq!(
            route_data(body, "routes/x").expect("data"),
            json!({"items": ["x"]})
        );
    }
}
