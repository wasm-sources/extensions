use std::collections::HashMap;

use ext_common::api::SourceError;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn int(value: &Value) -> Result<i64, SourceError> {
    value
        .as_i64()
        .ok_or_else(|| error("turbo-stream: index is not a number"))
}

fn key_text(value: &Value) -> Result<String, SourceError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => {
            Err(error("turbo-stream: key is not a primitive"))
        }
    }
}

fn resolve(index: i64, flat: &[Value], promises: &HashMap<i64, i64>) -> Result<Value, SourceError> {
    if index < 0 {
        return Ok(Value::Null);
    }
    let slot = usize::try_from(index).map_err(|_error| error("turbo-stream: index overflow"))?;
    let value = flat
        .get(slot)
        .ok_or_else(|| error("turbo-stream: index out of range"))?;
    match value {
        Value::Array(items) => {
            let Some(first) = items.first() else {
                return Ok(Value::Array(Vec::new()));
            };
            match first.as_str() {
                Some("P") => match items.get(1).map(int).transpose()? {
                    Some(promise) => match promises.get(&promise) {
                        Some(target) => resolve(*target, flat, promises),
                        None => Ok(Value::Null),
                    },
                    None => Ok(Value::Null),
                },
                Some("Z") => match items.get(1) {
                    Some(target) => resolve(int(target)?, flat, promises),
                    None => Ok(Value::Null),
                },
                Some("D") => items
                    .get(1)
                    .cloned()
                    .ok_or_else(|| error("turbo-stream: date without a value")),
                _ => {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        out.push(resolve(int(item)?, flat, promises)?);
                    }
                    Ok(Value::Array(out))
                }
            }
        }
        Value::Object(entries) => {
            let mut out = serde_json::Map::with_capacity(entries.len());
            for (key, value) in entries {
                let parsed: i64 = key
                    .trim_start_matches('_')
                    .parse()
                    .map_err(|_error| error("turbo-stream: bad key"))?;
                let name_slot = usize::try_from(parsed)
                    .map_err(|_error| error("turbo-stream: bad key index"))?;
                let name = key_text(
                    flat.get(name_slot)
                        .ok_or_else(|| error("turbo-stream: key out of range"))?,
                )?;
                out.insert(name, resolve(int(value)?, flat, promises)?);
            }
            Ok(Value::Object(out))
        }
        primitive @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            Ok(primitive.clone())
        }
    }
}

pub(crate) fn decode(body: &[u8]) -> Result<Value, SourceError> {
    let text = std::str::from_utf8(body).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut lines = text.lines();
    let first = lines
        .next()
        .ok_or_else(|| error("turbo-stream: empty body"))?;
    let parsed: Value = serde_json::from_str(first)
        .map_err(|error| SourceError::Other(format!("turbo-stream: {error}")))?;
    let Value::Array(mut flat) = parsed else {
        return Err(error("turbo-stream: first line is not an array"));
    };
    let mut promises = HashMap::new();
    for line in lines.filter(|line| !line.is_empty()) {
        let (head, payload) = line
            .split_once(':')
            .ok_or_else(|| error("turbo-stream: deferred line without a colon"))?;
        let value: Value = serde_json::from_str(payload)
            .map_err(|error| SourceError::Other(format!("turbo-stream: {error}")))?;
        let value_index = if let Value::Array(items) = value {
            let start = flat.len();
            flat.extend(items);
            i64::try_from(start).map_err(|_error| error("turbo-stream: body too large"))?
        } else {
            int(&value)?
        };
        if let Some(slot) = head.strip_prefix('P') {
            let promise: i64 = slot
                .parse()
                .map_err(|_error| error("turbo-stream: bad promise slot"))?;
            promises.insert(promise, value_index);
        }
    }
    resolve(0, &flat, &promises)
}

pub(crate) fn parse_route<T: DeserializeOwned>(body: &[u8], route: &str) -> Result<T, SourceError> {
    let decoded = decode(body)?;
    let data = decoded
        .get(route)
        .and_then(|page| page.get("data"))
        .cloned()
        .ok_or_else(|| error("turbo-stream: route data missing"))?;
    serde_json::from_value(data).map_err(|error| SourceError::Other(format!("route data: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_indirect_keys_and_values() {
        let body = br#"[{"_1":2},"route",{"_3":4},"data",{"_5":7},"field",7,"value"]"#;
        let value = decode(body).unwrap();
        assert_eq!(
            *value
                .get("route")
                .unwrap()
                .get("data")
                .unwrap()
                .get("field")
                .unwrap(),
            "value"
        );
    }

    #[test]
    fn dates_become_numbers_and_missing_promises_become_null() {
        let body = br#"[{"_1":2,"_3":4,"_5":6},"a",["D",1546128000000],"b",["P",9],"c",["Z",2]]"#;
        let value = decode(body).unwrap();
        assert_eq!(*value.get("a").unwrap(), 1_546_128_000_000_i64);
        assert_eq!(*value.get("b").unwrap(), Value::Null);
        assert_eq!(*value.get("c").unwrap(), 1_546_128_000_000_i64);
    }

    #[test]
    fn appends_deferred_arrays_before_resolving_promises() {
        let body = b"[{\"_1\":2},\"route\",{\"_3\":4},\"data\",[\"P\",5]]\nP5:[42]";
        let value = decode(body).unwrap();
        assert_eq!(*value.get("route").unwrap().get("data").unwrap(), 42);
    }

    #[test]
    fn rejects_bodies_that_are_not_turbo_streams() {
        assert!(decode(b"{}").is_err());
        assert!(decode(b"").is_err());
        assert!(decode(b"[]").is_err());
    }
}
