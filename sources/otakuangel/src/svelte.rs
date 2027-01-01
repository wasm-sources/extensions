use std::collections::HashMap;

use ext_common::api::SourceError;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    nodes: Option<Vec<Option<Node>>>,
    id: Option<i64>,
    data: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "type")]
    kind: String,
    data: Option<Vec<Value>>,
}

fn invalid_data() -> SourceError {
    SourceError::Other("Invalid Svelte route data".to_owned())
}

pub(crate) fn route_data(body: &str) -> Result<Option<Value>, SourceError> {
    let mut lines = body
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<Line>(line)
                .map_err(|error| SourceError::Other(error.to_string()))
        });
    let first = lines.next().ok_or_else(invalid_data)??;
    let mut chunks = HashMap::new();
    for line in lines {
        let line = line?;
        if line.kind == "chunk" {
            chunks.insert(
                line.id.ok_or_else(invalid_data)?,
                line.data.ok_or_else(invalid_data)?,
            );
        }
    }
    let page = first
        .nodes
        .as_ref()
        .and_then(|nodes| nodes.last())
        .ok_or_else(invalid_data)?;
    match page {
        Some(node) if node.kind == "data" => {
            let data = node.data.as_deref().ok_or_else(invalid_data)?;
            resolve(0, data, &chunks, 0).map(Some)
        }
        _ => Ok(None),
    }
}

fn resolve(
    index: i64,
    data: &[Value],
    chunks: &HashMap<i64, Vec<Value>>,
    depth: usize,
) -> Result<Value, SourceError> {
    if index < 0 {
        return Ok(Value::Null);
    }
    if depth >= 128 {
        return Err(invalid_data());
    }
    let resolve_ref = |value: &Value| {
        resolve(
            value.as_i64().ok_or_else(invalid_data)?,
            data,
            chunks,
            depth + 1,
        )
    };
    let value = usize::try_from(index)
        .ok()
        .and_then(|index| data.get(index))
        .ok_or_else(invalid_data)?;
    match value {
        Value::Array(items) => match items.first().and_then(Value::as_str) {
            Some("Date") => items.get(1).cloned().ok_or_else(invalid_data),
            Some("Promise") => {
                let id = resolve_ref(items.get(1).ok_or_else(invalid_data)?)?
                    .as_i64()
                    .ok_or_else(invalid_data)?;
                chunks.get(&id).map_or(Ok(Value::Null), |chunk| {
                    resolve(0, chunk, chunks, depth + 1)
                })
            }
            Some(_) => Ok(Value::Null),
            None => items
                .iter()
                .map(resolve_ref)
                .collect::<Result<_, _>>()
                .map(Value::Array),
        },
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| resolve_ref(value).map(|resolved| (key.clone(), resolved)))
            .collect::<Result<_, _>>()
            .map(Value::Object),
        primitive @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            Ok(primitive.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reconstructs_deferred_values_dates_and_negative_references() {
        let body = concat!(
            r#"{"type":"data","nodes":[null,{"type":"data","data":[{"lazy":1,"empty":-1},["Promise",2],9]}]}"#,
            "\n",
            r#"{"type":"chunk","id":9,"data":[[1,2],["Date","2000-01-02T03:04:05Z"],"text"]}"#,
        );
        assert_eq!(
            route_data(body).unwrap(),
            Some(json!({
                "lazy": ["2000-01-02T03:04:05Z", "text"],
                "empty": null
            }))
        );
    }
}
