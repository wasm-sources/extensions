use ext_common::api::SourceError;
use serde_json::Value;

const DATA_NODE_MISSING: &str =
    "Data node not found in SvelteKit response (manga likely removed or url changed)";

fn fail(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

pub(crate) fn decode_body(body: &str) -> Result<Value, SourceError> {
    let first = body
        .lines()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| fail("Empty response"))?;
    let parsed: Value = serde_json::from_str(first)
        .map_err(|error| fail(&format!("invalid svelte json: {error}")))?;
    let nodes = parsed
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| fail("missing nodes in SvelteKit response"))?;
    let data = nodes
        .iter()
        .rev()
        .find(|node| node.get("type").and_then(Value::as_str) == Some("data"))
        .and_then(|node| node.get("data"))
        .ok_or_else(|| fail(DATA_NODE_MISSING))?;
    decode_pool(data)
}

pub(crate) fn decode_pool(pool: &Value) -> Result<Value, SourceError> {
    let items = pool
        .as_array()
        .ok_or_else(|| fail("data node is not an array"))?;
    let first = items
        .first()
        .ok_or_else(|| fail("Empty data array in SvelteKit response"))?;
    Ok(resolve(items, first))
}

fn resolve(pool: &[Value], element: &Value) -> Value {
    match element {
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| resolve_ref(pool, item)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), resolve_ref(pool, value)))
                .collect(),
        ),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            other.clone()
        }
    }
}

fn resolve_ref(pool: &[Value], element: &Value) -> Value {
    let Some(index) = element.as_i64() else {
        return resolve(pool, element);
    };
    if index < 0 {
        return Value::Null;
    }
    let Ok(index) = usize::try_from(index) else {
        return element.clone();
    };
    match pool.get(index) {
        Some(value @ (Value::Array(_) | Value::Object(_))) => resolve(pool, value),
        Some(other) => other.clone(),
        None => element.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_pool_references_into_a_plain_tree() {
        let pool = json!([{"title": 1, "list": 2}, "x", [3, 4], "a", "b"]);
        assert_eq!(
            decode_pool(&pool).ok(),
            Some(json!({"title": "x", "list": ["a", "b"]}))
        );
    }

    #[test]
    fn keeps_primitives_and_out_of_range_indices() {
        let pool = json!([{"year": 1.5, "far": 99, "negative": -1}, true]);
        assert_eq!(
            decode_pool(&pool).ok(),
            Some(json!({"year": 1.5, "far": 99, "negative": null}))
        );
    }

    #[test]
    fn picks_the_last_data_node_of_the_first_line() {
        let body = "\n{\"nodes\":[{\"type\":\"data\",\"data\":[0]},{\"type\":\"skip\"},{\"type\":\"data\",\"data\":[7]}]}\n{\"type\":\"chunk\"}\n";
        assert_eq!(decode_body(body).ok(), Some(json!(7)));
    }

    #[test]
    fn reports_a_missing_data_node() {
        let body = "{\"nodes\":[{\"type\":\"error\",\"error\":{}}]}";
        assert!(decode_body(body).is_err());
    }
}
