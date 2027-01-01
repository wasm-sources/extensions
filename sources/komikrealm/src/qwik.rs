use std::fmt;

use ext_common::api::SourceError;
use serde::Deserialize;
use serde::de::{MapAccess, SeqAccess, Visitor};

#[derive(Clone, Debug)]
pub(crate) enum Json {
    Null,
    #[expect(
        dead_code,
        reason = "Qwik data carries booleans, which this source never reads"
    )]
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

impl Json {
    pub(crate) fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(values) => Some(values),
            Self::Null
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Float(_)
            | Self::String(_)
            | Self::Object(_) => None,
        }
    }

    pub(crate) fn as_object(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Object(fields) => Some(fields),
            Self::Null
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Float(_)
            | Self::String(_)
            | Self::Array(_) => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            Self::Null
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Float(_)
            | Self::Array(_)
            | Self::Object(_) => None,
        }
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are doubles in the original"
    )]
    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some(*value as f64),
            Self::Float(value) => Some(*value),
            Self::Null | Self::Bool(_) | Self::String(_) | Self::Array(_) | Self::Object(_) => None,
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Self> {
        self.as_object()?
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    pub(crate) fn has_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    fn content(&self) -> Result<&str, SourceError> {
        self.as_str()
            .ok_or_else(|| SourceError::Other("Qwik index is not a string".to_owned()))
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(JsonVisitor)
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Json, E> {
        Ok(Json::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Json, E> {
        Ok(Json::Int(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Json, E> {
        Ok(u64_json(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Json, E> {
        Ok(Json::Float(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Json, E> {
        Ok(Json::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Json, E> {
        Ok(Json::String(value))
    }

    fn visit_unit<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_none<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_some<D>(self, deserializer: D) -> Result<Json, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(Self)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Json, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element::<Json>()? {
            values.push(value);
        }
        Ok(Json::Array(values))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Json, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut fields = Vec::new();
        while let Some((key, value)) = map.next_entry::<String, Json>()? {
            fields.push((key, value));
        }
        Ok(Json::Object(fields))
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "Qwik values above i64::MAX do not occur"
)]
fn u64_json(value: u64) -> Json {
    i64::try_from(value).map_or(Json::Float(value as f64), Json::Int)
}

#[derive(Deserialize)]
pub(crate) struct QwikData {
    #[serde(rename = "_entry")]
    entry: String,
    #[serde(rename = "_objs")]
    objs: Vec<Json>,
}

impl QwikData {
    pub(crate) fn decode(&self) -> Result<Json, SourceError> {
        self.resolve(&self.entry)
    }

    fn resolve(&self, index: &str) -> Result<Json, SourceError> {
        let position = usize::from_str_radix(index, 36)
            .map_err(|error| SourceError::Other(format!("invalid Qwik index {index}: {error}")))?;
        let value = self
            .objs
            .get(position)
            .ok_or_else(|| SourceError::Other(format!("Qwik index {index} is out of range")))?;
        match value {
            Json::Object(fields) => fields
                .iter()
                .map(|(key, value)| Ok((key.clone(), self.resolve(value.content()?)?)))
                .collect::<Result<Vec<_>, SourceError>>()
                .map(Json::Object),
            Json::Array(values) => values
                .iter()
                .map(|value| self.resolve(value.content()?))
                .collect::<Result<Vec<_>, SourceError>>()
                .map(Json::Array),
            Json::String(text) if text.starts_with('\u{1}') => Ok(Json::Null),
            Json::String(text) if text.starts_with(|c: char| c < ' ') => {
                Ok(Json::String(text[1..].to_owned()))
            }
            other @ (Json::Null
            | Json::Bool(_)
            | Json::Int(_)
            | Json::Float(_)
            | Json::String(_)) => Ok(other.clone()),
        }
    }
}

pub(crate) fn first_loader(
    data: &Json,
    predicate: impl Fn(&Json) -> bool,
) -> Result<&Json, SourceError> {
    data.get("loaders")
        .and_then(Json::as_object)
        .ok_or_else(|| SourceError::Other("route data without loaders".to_owned()))?
        .iter()
        .map(|(_, value)| value)
        .find(|value| predicate(value))
        .ok_or_else(|| SourceError::Other("no matching route loader".to_owned()))
}

pub(crate) fn is_series_list(value: &Json) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(|item| item.has_key("slug")))
}

pub(crate) fn has_chapters(value: &Json) -> bool {
    value.has_key("chapters")
}

pub(crate) fn has_data(value: &Json) -> bool {
    value.has_key("data")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(text: &str) -> Json {
        serde_json::from_str::<QwikData>(text)
            .unwrap()
            .decode()
            .unwrap()
    }

    #[test]
    fn decode_resolves_indexes_and_typed_values() {
        let decoded = decode(
            r#"{"_entry":"0","_objs":[{"a":"1","b":"3","c":"4","d":"5"},"plain","unused","\u0001","\u0006date","end"]}"#,
        );
        let object = decoded.as_object().unwrap();
        assert_eq!(object.first().unwrap().0, "a");
        assert_eq!(object.first().unwrap().1.as_str(), Some("plain"));
        assert!(matches!(object.get(1).unwrap().1, Json::Null));
        assert_eq!(object.get(2).unwrap().1.as_str(), Some("date"));
        assert_eq!(object.get(3).unwrap().1.as_str(), Some("end"));
    }

    #[test]
    fn decode_keeps_numbers_and_booleans() {
        let decoded = decode(r#"{"_entry":"0","_objs":[["1","2","3"],7,true,"x"]}"#);
        let items = decoded.as_array().unwrap();
        assert_eq!(items.first().unwrap().as_f64(), Some(7.0));
        assert!(matches!(*items.get(1).unwrap(), Json::Bool(_)));
        assert_eq!(items.get(2).unwrap().as_str(), Some("x"));
    }

    #[test]
    fn first_loader_picks_the_matching_value_in_order() {
        let decoded =
            decode(r#"{"_entry":"0","_objs":[{"loaders":"1"},{"a":"2","b":"3"},"one","two"]}"#);
        let loader = first_loader(&decoded, |value| value.as_str() == Some("two")).unwrap();
        assert_eq!(loader.as_str(), Some("two"));
    }

    #[test]
    fn series_list_requires_objects_with_a_slug() {
        let decoded =
            decode(r#"{"_entry":"0","_objs":[["1","2"],{"slug":"3"},{"slug":"4"},"a","b"]}"#);
        assert!(is_series_list(&decoded));
        let decoded =
            decode(r#"{"_entry":"0","_objs":[["1","2"],{"id":"3"},{"slug":"4"},"a","b"]}"#);
        assert!(!is_series_list(&decoded));
    }
}
