use ext_common::api::SourceError;
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};

const REST_URL: &str = "https://firestore.googleapis.com/v1";

pub(crate) struct Document {
    pub id: String,
    pub fields: Map<String, Value>,
}

#[derive(Deserialize)]
struct ListResponse {
    #[serde(default)]
    documents: Vec<Value>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[must_use]
pub(crate) fn document_url(project: &str, path: &str, key: &str, mask: &[&str]) -> String {
    let mut url =
        format!("{REST_URL}/projects/{project}/databases/(default)/documents/{path}?key={key}");
    for field in mask {
        url.push_str("&mask.fieldPaths=");
        url.push_str(field);
    }
    url
}

pub(crate) async fn get_document(
    net: &Net,
    project: &str,
    path: &str,
    key: &str,
    mask: &[&str],
) -> Result<Document, SourceError> {
    let response = net
        .send(Request::get(document_url(project, path, key, mask)))
        .await?
        .success()?;
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|error| SourceError::Other(format!("json: {error}")))?;
    decode_document(&value)
}

pub(crate) async fn list_all_documents(
    net: &Net,
    project: &str,
    path: &str,
    key: &str,
    page_size: u32,
    mask: &[&str],
) -> Result<Vec<Document>, SourceError> {
    let mut documents = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut url = document_url(project, path, key, mask);
        url.push_str("&pageSize=");
        url.push_str(&page_size.to_string());
        if let Some(token) = token.as_deref() {
            url.push_str("&pageToken=");
            url.push_str(token);
        }
        let response = net.send(Request::get(url)).await?.success()?;
        let page: ListResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        for document in &page.documents {
            documents.push(decode_document(document)?);
        }
        token = page.next_page_token.filter(|token| !token.is_empty());
        if token.is_none() {
            return Ok(documents);
        }
    }
}

fn decode_document(value: &Value) -> Result<Document, SourceError> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("document without a name".to_owned()))?;
    let empty = Map::new();
    let fields = value
        .get("fields")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    Ok(Document {
        id: name.rsplit('/').next().unwrap_or(name).to_owned(),
        fields: decode_fields(fields)?,
    })
}

fn decode_fields(fields: &Map<String, Value>) -> Result<Map<String, Value>, SourceError> {
    let mut decoded = Map::new();
    for (name, value) in fields {
        let value = decode_value(value)?;
        if !value.is_null() {
            decoded.insert(name.clone(), value);
        }
    }
    Ok(decoded)
}

fn decode_value(value: &Value) -> Result<Value, SourceError> {
    let Some(kind) = value.as_object() else {
        return Ok(Value::Null);
    };
    if let Some(boolean) = kind.get("booleanValue") {
        return Ok(boolean.clone());
    }
    if let Some(integer) = kind.get("integerValue") {
        let text = integer.as_str().unwrap_or_default();
        let number = text
            .parse::<i64>()
            .map_err(|error| SourceError::Other(format!("integerValue: {error}")))?;
        return Ok(Value::from(number));
    }
    if let Some(double) = kind.get("doubleValue") {
        return Ok(double.clone());
    }
    if let Some(timestamp) = kind.get("timestampValue") {
        return Ok(timestamp.clone());
    }
    if let Some(string) = kind.get("stringValue") {
        return Ok(string.clone());
    }
    if let Some(bytes) = kind.get("bytesValue") {
        return Ok(bytes.clone());
    }
    if let Some(reference) = kind.get("referenceValue") {
        return Ok(reference.clone());
    }
    if let Some(point) = kind.get("geoPointValue").and_then(Value::as_object) {
        let latitude = point
            .get("latitude")
            .cloned()
            .unwrap_or_else(|| Value::from(0.0));
        let longitude = point
            .get("longitude")
            .cloned()
            .unwrap_or_else(|| Value::from(0.0));
        return Ok(serde_json::json!({
            "latitude": latitude,
            "longitude": longitude,
        }));
    }
    if let Some(array) = kind.get("arrayValue").and_then(Value::as_object) {
        let values = array.get("values").and_then(Value::as_array);
        let mut decoded = Vec::new();
        for element in values.into_iter().flatten() {
            decoded.push(decode_value(element)?);
        }
        return Ok(Value::Array(decoded));
    }
    if let Some(map) = kind.get("mapValue").and_then(Value::as_object) {
        let fields = map
            .get("fields")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        return Ok(Value::Object(decode_fields(&fields)?));
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn document_url_lists_the_key_then_the_mask() {
        let url = document_url("p", "a/b", "k", &["x", "y"]);
        assert_eq!(
            url,
            "https://firestore.googleapis.com/v1/projects/p/databases/(default)/documents/a/b?key=k&mask.fieldPaths=x&mask.fieldPaths=y"
        );
    }

    #[test]
    fn typed_values_become_plain_json() {
        let value = json!({
            "name": "projects/p/databases/(default)/documents/a/d1",
            "fields": {
                "n": {"integerValue": "42"},
                "t": {"timestampValue": "2026-01-02T03:04:05Z"},
                "a": {"arrayValue": {"values": [{"stringValue": "x"}, {"nullValue": null}]}},
                "m": {"mapValue": {"fields": {"k": {"booleanValue": true}}}},
                "gone": {"nullValue": null}
            }
        });
        let document = decode_document(&value).unwrap();
        assert_eq!(document.id, "d1");
        assert_eq!(*document.fields.get("n").unwrap(), json!(42));
        assert_eq!(
            *document.fields.get("t").unwrap(),
            json!("2026-01-02T03:04:05Z")
        );
        assert_eq!(*document.fields.get("a").unwrap(), json!(["x", null]));
        assert_eq!(*document.fields.get("m").unwrap(), json!({"k": true}));
        assert!(!document.fields.contains_key("gone"));
    }

    #[test]
    fn integer_values_must_be_numbers() {
        let value = json!({"fields": {"n": {"integerValue": "nope"}}});
        assert!(decode_document(&value).is_err());
    }
}
