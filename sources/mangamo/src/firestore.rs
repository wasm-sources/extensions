use ext_common::api::SourceError;
use ext_common::{Net, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use url::Url;

const REST_URL: &str = "https://firestore.googleapis.com/v1";
const PROJECT: &str = "mangamoapp1";

pub(crate) struct Document {
    pub fields: Map<String, Value>,
}

impl Document {
    pub(crate) fn fields_as<T: DeserializeOwned>(&self) -> Result<T, SourceError> {
        serde_json::from_value(Value::Object(self.fields.clone()))
            .map_err(|error| SourceError::Other(format!("invalid document: {error}")))
    }
}

pub(crate) fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(crate) fn typed_bool(value: bool) -> String {
    format!("{{\"booleanValue\":{value}}}")
}

pub(crate) fn typed_string(value: &str) -> String {
    format!("{{\"stringValue\":{}}}", json_string(value))
}

pub(crate) fn field_filter(path: &str, op: &str, value: &str) -> String {
    format!(
        "{{\"fieldFilter\":{{\"field\":{{\"fieldPath\":{}}},\"op\":{},\"value\":{value}}}}}",
        json_string(path),
        json_string(op)
    )
}

pub(crate) fn and_filter(filters: &[String]) -> String {
    format!(
        "{{\"compositeFilter\":{{\"op\":\"AND\",\"filters\":[{}]}}}}",
        filters.join(",")
    )
}

pub(crate) struct Query {
    pub select: Vec<String>,
    pub collection: String,
    pub where_filter: Option<String>,
    pub order_by: Vec<(String, bool)>,
    pub offset: Option<i32>,
    pub limit: Option<i32>,
}

impl Query {
    pub(crate) fn body(&self) -> String {
        let fields: Vec<String> = self
            .select
            .iter()
            .map(|field| format!("{{\"fieldPath\":{}}}", json_string(field)))
            .collect();
        let mut parts = vec![
            format!("\"select\":{{\"fields\":[{}]}}", fields.join(",")),
            format!(
                "\"from\":[{{\"collectionId\":{}}}]",
                json_string(&self.collection)
            ),
        ];
        if let Some(filter) = &self.where_filter {
            parts.push(format!("\"where\":{filter}"));
        }
        if !self.order_by.is_empty() {
            let orders: Vec<String> = self
                .order_by
                .iter()
                .map(|(field, descending)| {
                    format!(
                        "{{\"field\":{{\"fieldPath\":{}}},\"direction\":\"{}\"}}",
                        json_string(field),
                        if *descending {
                            "DESCENDING"
                        } else {
                            "ASCENDING"
                        }
                    )
                })
                .collect();
            parts.push(format!("\"orderBy\":[{}]", orders.join(",")));
        }
        if let Some(offset) = self.offset {
            parts.push(format!("\"offset\":{offset}"));
        }
        if let Some(limit) = self.limit {
            parts.push(format!("\"limit\":{limit}"));
        }
        format!("{{\"structuredQuery\":{{{}}}}}", parts.join(","))
    }
}

fn documents_url(path: &str) -> Result<Url, SourceError> {
    let joined = if path.is_empty() {
        String::from("documents")
    } else {
        format!("documents/{path}")
    };
    parse_url(&joined)
}

fn parse_url(joined: &str) -> Result<Url, SourceError> {
    Url::parse(&format!(
        "{REST_URL}/projects/{PROJECT}/databases/(default)/{joined}"
    ))
    .map_err(|error| SourceError::Other(error.to_string()))
}

fn auth(request: Request, token: &str) -> Request {
    request.header("Authorization", format!("Bearer {token}"))
}

fn check(response: &Response) -> Result<(), SourceError> {
    if response.is_success() {
        return Ok(());
    }
    let is_json = response
        .header("content-type")
        .is_some_and(|value| value.to_ascii_lowercase().contains("json"));
    if !is_json {
        return Err(SourceError::Http {
            code: response.code,
        });
    }
    let parsed: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    let body = match &parsed {
        Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => other.clone(),
    };
    let status = body
        .get("error")
        .and_then(|error| error.get("status"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if status.is_empty() {
        return Err(SourceError::Http {
            code: response.code,
        });
    }
    Err(SourceError::Io {
        host_unreachable: false,
    })
}

pub(crate) async fn get_document(
    net: &Net,
    path: &str,
    mask: &[&str],
    token: &str,
) -> Result<Document, SourceError> {
    let mut url = documents_url(path)?;
    if !mask.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(mask.iter().map(|field| ("mask.fieldPaths", *field)));
    }
    let response = net.send(auth(Request::get(url.as_str()), token)).await?;
    check(&response)?;
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|error| SourceError::Other(format!("invalid document: {error}")))?;
    Ok(to_document(&value))
}

pub(crate) async fn run_query(
    net: &Net,
    parent: &str,
    query: &Query,
    token: &str,
) -> Result<Vec<Document>, SourceError> {
    let joined = if parent.is_empty() {
        String::from("documents:runQuery")
    } else {
        format!("documents/{parent}:runQuery")
    };
    let url = parse_url(&joined)?;
    let request = Request::post(url.as_str(), query.body().into_bytes())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("X-Requested-With", "XMLHttpRequest");
    let response = net.send(auth(request, token)).await?;
    check(&response)?;
    let results: Vec<Value> = serde_json::from_slice(&response.body)
        .map_err(|error| SourceError::Other(format!("invalid query: {error}")))?;
    Ok(results
        .iter()
        .filter_map(|result| result.get("document"))
        .map(to_document)
        .collect())
}

fn to_document(value: &Value) -> Document {
    let fields = value
        .get("fields")
        .and_then(Value::as_object)
        .map_or_else(Map::new, |fields| {
            fields
                .iter()
                .filter_map(|(key, value)| {
                    typed_value(value).map(|converted| (key.clone(), converted))
                })
                .collect()
        });
    Document { fields }
}

fn typed_value(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    if let Some(boolean) = object.get("booleanValue") {
        return Some(boolean.clone());
    }
    if let Some(integer) = object.get("integerValue").and_then(Value::as_str) {
        return integer.parse::<i64>().ok().map(Value::from);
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
    if let Some(array) = object.get("arrayValue") {
        let values =
            array
                .get("values")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |values| {
                    values
                        .iter()
                        .map(|value| typed_value(value).unwrap_or(Value::Null))
                        .collect()
                });
        return Some(Value::Array(values));
    }
    if let Some(map) = object.get("mapValue") {
        let fields: Map<String, Value> =
            map.get("fields")
                .and_then(Value::as_object)
                .map_or_else(Map::new, |fields| {
                    fields
                        .iter()
                        .filter_map(|(key, value)| {
                            typed_value(value).map(|converted| (key.clone(), converted))
                        })
                        .collect()
                });
        return Some(Value::Object(fields));
    }
    None
}
