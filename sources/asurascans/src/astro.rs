use ext_common::api::SourceError;
use scraper::Html;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::html::selector;

pub(crate) fn unwrap_astro(value: &Value) -> Value {
    match value {
        Value::Array(items) if items.is_empty() => Value::Null,
        Value::Array(items) if items.len() == 1 && items.first().is_some_and(Value::is_i64) => {
            Value::Null
        }
        Value::Array(items) if items.len() == 2 && items.first().is_some_and(Value::is_i64) => {
            items.get(1).map_or(Value::Null, unwrap_astro)
        }
        Value::Array(items) => Value::Array(items.iter().map(unwrap_astro).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), unwrap_astro(value)))
                .collect(),
        ),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            other.clone()
        }
    }
}

pub(crate) fn extract(document: &Html, keys: &[&str]) -> Result<Value, SourceError> {
    let all = selector("*")?;
    let lowered_keys: Vec<String> = keys.iter().map(|key| key.to_lowercase()).collect();
    let element = document
        .select(&all)
        .find(|element| {
            element.attr("props").is_some_and(|props| {
                let lowered = props.to_lowercase();
                lowered_keys.iter().all(|key| lowered.contains(key))
            })
        })
        .ok_or_else(|| SourceError::Other(format!("Unable to find prop with {keys:?}")))?;
    let props = element.attr("props").unwrap_or_default();
    let parsed: Value = serde_json::from_str(props)
        .map_err(|error| SourceError::Other(format!("invalid astro props: {error}")))?;
    Ok(unwrap_astro(&parsed))
}

pub(crate) fn extract_typed<T: DeserializeOwned>(
    document: &Html,
    keys: &[&str],
) -> Result<T, SourceError> {
    let value = extract(document, keys)?;
    serde_json::from_value(value)
        .map_err(|error| SourceError::Other(format!("invalid astro prop: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_devalue_primitives_and_arrays() {
        let value = serde_json::json!({
            "title": [0, "T"],
            "missing": [0],
            "genres": [1, [[0, {"name": [0, "Action"], "slug": [0, "action"]}]]],
            "empty": []
        });
        let unwrapped = unwrap_astro(&value);
        assert_eq!(*unwrapped.get("title").unwrap(), serde_json::json!("T"));
        assert_eq!(*unwrapped.get("missing").unwrap(), Value::Null);
        assert_eq!(*unwrapped.get("empty").unwrap(), Value::Null);
        assert_eq!(
            *unwrapped
                .get("genres")
                .unwrap()
                .get(0)
                .unwrap()
                .get("name")
                .unwrap(),
            serde_json::json!("Action")
        );
    }

    #[test]
    fn extracts_props_containing_all_keys() {
        let html = r#"<div props="{&quot;title&quot;:[0,&quot;A&quot;]}"></div>
            <div props="{&quot;title&quot;:[0,&quot;B&quot;],&quot;description&quot;:[0,&quot;D&quot;]}"></div>"#;
        let document = Html::parse_document(html);
        let value = extract(&document, &["title", "description"]).expect("props");
        assert_eq!(*value.get("title").unwrap(), serde_json::json!("B"));
        assert!(extract(&document, &["nope"]).is_err());
    }
}
