use ext_common::api::SourceError;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

pub(crate) fn islands(document: &Html, component: &str) -> Result<Vec<Value>, SourceError> {
    let css = format!("astro-island[component-url*=\"/{component}.\"]");
    let selector = Selector::parse(&css).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut results = Vec::new();
    for element in document.select(&selector) {
        let Some(raw) = element.value().attr("props") else {
            continue;
        };
        let parsed: Map<String, Value> =
            serde_json::from_str(raw).map_err(|error| SourceError::Other(error.to_string()))?;
        let unwrapped: Map<String, Value> = parsed
            .into_iter()
            .map(|(key, prop)| (key, unwrap_prop(prop)))
            .collect();
        results.push(Value::Object(unwrapped));
    }
    Ok(results)
}

fn unwrap_prop(prop: Value) -> Value {
    let Value::Array(mut items) = prop else {
        return Value::Null;
    };
    if items.len() < 2 {
        return Value::Null;
    }
    match items.swap_remove(1) {
        Value::Array(list) => Value::Array(list.into_iter().map(unwrap_prop).collect()),
        Value::Object(obj) => {
            Value::Object(obj.into_iter().map(|(k, v)| (k, unwrap_prop(v))).collect())
        }
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => other,
    }
}
