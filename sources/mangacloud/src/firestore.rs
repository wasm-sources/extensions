use serde_json::{Map, Number, Value};

pub(crate) struct Document {
    pub name: String,
    pub fields: Map<String, Value>,
}

impl Document {
    pub(crate) fn id(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or_default()
    }
}

pub(crate) struct Page {
    pub documents: Vec<Document>,
    pub next_page_token: Option<String>,
}

pub(crate) fn to_document(value: &Value) -> Option<Document> {
    let name = value.get("name")?.as_str()?.to_owned();
    let fields = value
        .get("fields")
        .and_then(Value::as_object)
        .map_or_else(Map::new, convert_fields);
    Some(Document { name, fields })
}

fn convert_fields(fields: &Map<String, Value>) -> Map<String, Value> {
    fields
        .iter()
        .filter_map(|(key, value)| convert_typed(value).map(|value| (key.clone(), value)))
        .collect()
}

fn convert_typed(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    if let Some(boolean) = object.get("booleanValue") {
        return Some(boolean.clone());
    }
    if let Some(integer) = object.get("integerValue") {
        let parsed = integer.as_str().and_then(|text| text.parse::<i64>().ok())?;
        return Some(Value::Number(Number::from(parsed)));
    }
    if let Some(double) = object.get("doubleValue") {
        return Some(double.clone());
    }
    for key in [
        "timestampValue",
        "stringValue",
        "bytesValue",
        "referenceValue",
    ] {
        if let Some(text) = object.get(key) {
            return Some(text.clone());
        }
    }
    if let Some(point) = object.get("geoPointValue") {
        let latitude = point.get("latitude").cloned().unwrap_or_default();
        let longitude = point.get("longitude").cloned().unwrap_or_default();
        let mut map = Map::new();
        map.insert("latitude".to_owned(), latitude);
        map.insert("longitude".to_owned(), longitude);
        return Some(Value::Object(map));
    }
    if let Some(array) = object.get("arrayValue") {
        let values = array
            .get("values")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        return Some(Value::Array(
            values
                .iter()
                .map(|entry| convert_typed(entry).unwrap_or(Value::Null))
                .collect(),
        ));
    }
    if let Some(map) = object.get("mapValue") {
        let fields = map.get("fields").and_then(Value::as_object);
        return Some(Value::Object(fields.map_or_else(Map::new, convert_fields)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_typed_values_to_plain_json() {
        let value: Value = serde_json::from_str(
            r#"{
                "name": "projects/p/databases/(default)/documents/cloudmangas/abc",
                "fields": {
                    "title": {"stringValue": "Spare Me"},
                    "chapterNumber": {"integerValue": "64"},
                    "updatedAt": {"timestampValue": "2026-11-17T22:37:14.705Z"},
                    "genres": {"arrayValue": {"values": [{"stringValue": "دراما"}, {"nullValue": null}]}},
                    "missing": {"nullValue": null}
                }
            }"#,
        )
        .expect("json");
        let document = to_document(&value).expect("document");
        assert_eq!(document.id(), "abc");
        assert_eq!(
            document.fields.get("title"),
            Some(&Value::String("Spare Me".to_owned()))
        );
        assert_eq!(
            document.fields.get("chapterNumber"),
            Some(&Value::Number(Number::from(64)))
        );
        assert_eq!(
            document.fields.get("genres"),
            Some(&serde_json::json!(["دراما", null]))
        );
        assert!(!document.fields.contains_key("missing"));
    }
}
