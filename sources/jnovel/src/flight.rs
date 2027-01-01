use serde::de::DeserializeOwned;
use serde_json::Value;

pub(crate) fn extract<T: DeserializeOwned>(
    body: &str,
    predicate: &dyn Fn(&Value) -> bool,
) -> Option<T> {
    for line in body.lines() {
        let Some((_, payload)) = line.split_once(':') else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        if let Some(found) = find(&value, predicate)
            && let Ok(parsed) = serde_json::from_value(found.clone())
        {
            return Some(parsed);
        }
    }
    None
}

fn find<'a>(value: &'a Value, predicate: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if predicate(value) {
        return Some(value);
    }
    match value {
        Value::Object(fields) => fields.values().find_map(|value| find(value, predicate)),
        Value::Array(items) => items.iter().find_map(|value| find(value, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_a_nested_object_in_a_flight_row() {
        let body = "0:{\"a\":1}\n1:[\"$\",\"div\",null,{\"seriesList\":{\"series\":[],\"nextPageToken\":\"\"}}]\n";
        let found: Option<Value> = extract(body, &|value| value.get("seriesList").is_some());
        assert_eq!(
            found,
            Some(json!({"seriesList": {"series": [], "nextPageToken": ""}}))
        );
    }

    #[test]
    fn skips_rows_that_are_not_json() {
        let body = "5:X\n:HL[\"/a.css\",\"style\"]\n2:{\"volumes\":[]}\n";
        let found: Option<Value> = extract(body, &|value| value.get("volumes").is_some());
        assert_eq!(found, Some(json!({"volumes": []})));
    }
}
