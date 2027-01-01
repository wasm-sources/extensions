use std::collections::HashMap;
use std::fmt::Write;

use ext_common::api::SourceError;
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SerovalValue {
    Bool(bool),
    Int(i64),
    String(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

pub(crate) fn seroval_payload(data: &SerovalValue) -> String {
    let wrapped = SerovalValue::Object(vec![("data".to_owned(), data.clone())]);
    let mut next_id = 0usize;
    let mut out = String::new();
    out.push_str("{\"t\":");
    write_node(&wrapped, &mut next_id, &mut out);
    out.push_str(",\"f\":127,\"m\":[]}");
    out
}

fn write_node(value: &SerovalValue, next_id: &mut usize, out: &mut String) {
    match value {
        SerovalValue::Object(entries) => {
            let id = *next_id;
            *next_id += 1;
            let _formatted = write!(out, "{{\"t\":10,\"i\":{id},\"p\":{{\"k\":[");
            for (idx, (key, _)) in entries.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                push_json_string(key, out);
            }
            out.push_str("],\"v\":[");
            for (idx, (_, val)) in entries.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_node(val, next_id, out);
            }
            out.push_str("]},\"o\":0}");
        }
        SerovalValue::Array(items) => {
            let id = *next_id;
            *next_id += 1;
            let _formatted = write!(out, "{{\"t\":9,\"i\":{id},\"a\":[");
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_node(item, next_id, out);
            }
            out.push_str("],\"o\":0}");
        }
        SerovalValue::Bool(flag) => {
            let code = if *flag { 2 } else { 3 };
            let _formatted = write!(out, "{{\"t\":2,\"s\":{code}}}");
        }
        SerovalValue::Int(num) => {
            let _formatted = write!(out, "{{\"t\":0,\"s\":{num}}}");
        }
        SerovalValue::String(text) => {
            out.push_str("{\"t\":1,\"s\":");
            push_json_string(&serialize_string(text), out);
            out.push('}');
        }
    }
}

fn push_json_string(value: &str, out: &mut String) {
    if let Ok(encoded) = serde_json::to_string(value) {
        out.push_str(&encoded);
    }
}

pub(crate) fn server_fn_result(root: &Value) -> Result<Option<Value>, SourceError> {
    let props = root
        .get("p")
        .and_then(Value::as_object)
        .ok_or_else(|| SourceError::Other("missing seroval root properties".to_owned()))?;
    let keys = props
        .get("k")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::Other("missing seroval keys".to_owned()))?;
    let values = props
        .get("v")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::Other("missing seroval values".to_owned()))?;

    let result_idx = keys
        .iter()
        .position(|k| k.as_str() == Some("result"))
        .ok_or_else(|| SourceError::Other("missing seroval result key".to_owned()))?;
    let result_node = values
        .get(result_idx)
        .ok_or_else(|| SourceError::Other("missing seroval result value".to_owned()))?;

    let mut refs = HashMap::new();
    let result = decode_node(result_node, &mut refs)?;
    if !result.is_null() {
        return Ok(Some(result));
    }

    let error_node = keys
        .iter()
        .position(|k| k.as_str() == Some("error"))
        .and_then(|idx| values.get(idx));
    let is_not_found = error_node.is_some_and(|err| {
        err.get("t").and_then(Value::as_i64) == Some(10)
            && err
                .get("p")
                .and_then(|p| p.get("k"))
                .and_then(Value::as_array)
                .is_some_and(|ks| ks.iter().any(|k| k.as_str() == Some("isNotFound")))
    });
    if is_not_found {
        Ok(None)
    } else {
        Err(SourceError::Other("Server error".to_owned()))
    }
}

fn decode_node(node: &Value, refs: &mut HashMap<i64, Value>) -> Result<Value, SourceError> {
    let node_type = node
        .get("t")
        .and_then(Value::as_i64)
        .ok_or_else(|| SourceError::Other("missing seroval node type".to_owned()))?;

    let value = match node_type {
        0 => node
            .get("s")
            .cloned()
            .ok_or_else(|| SourceError::Other("missing seroval primitive".to_owned()))?,
        1 => {
            let raw = node
                .get("s")
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other("missing seroval string".to_owned()))?;
            Value::String(deserialize_string(raw))
        }
        2 => match node.get("s").and_then(Value::as_i64) {
            Some(2) => Value::Bool(true),
            Some(3) => Value::Bool(false),
            _ => Value::Null,
        },
        4 => {
            let id = node
                .get("i")
                .and_then(Value::as_i64)
                .ok_or_else(|| SourceError::Other("missing seroval ref id".to_owned()))?;
            return refs
                .get(&id)
                .cloned()
                .ok_or_else(|| SourceError::Other(format!("unknown seroval ref {id}")));
        }
        9 => {
            let items = node
                .get("a")
                .and_then(Value::as_array)
                .ok_or_else(|| SourceError::Other("missing seroval array".to_owned()))?;
            let mut decoded = Vec::with_capacity(items.len());
            for item in items {
                decoded.push(decode_node(item, refs)?);
            }
            Value::Array(decoded)
        }
        10 | 11 => {
            let props = node
                .get("p")
                .and_then(Value::as_object)
                .ok_or_else(|| SourceError::Other("missing seroval object props".to_owned()))?;
            let keys = props
                .get("k")
                .and_then(Value::as_array)
                .ok_or_else(|| SourceError::Other("missing seroval object keys".to_owned()))?;
            let values = props
                .get("v")
                .and_then(Value::as_array)
                .ok_or_else(|| SourceError::Other("missing seroval object values".to_owned()))?;
            let mut map = Map::with_capacity(keys.len());
            for (k, v) in keys.iter().zip(values.iter()) {
                let key = k
                    .as_str()
                    .ok_or_else(|| SourceError::Other("non-string seroval key".to_owned()))?;
                map.insert(key.to_owned(), decode_node(v, refs)?);
            }
            Value::Object(map)
        }
        other => {
            return Err(SourceError::Other(format!(
                "Unsupported seroval node {other}"
            )));
        }
    };

    if let Some(id) = node.get("i").and_then(Value::as_i64) {
        refs.insert(id, value.clone());
    }
    Ok(value)
}

fn serialize_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\u{000C}' => out.push_str("\\f"),
            '<' => out.push_str("\\x3C"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            other => out.push(other),
        }
    }
    out
}

fn deserialize_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find('\\') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(stripped) = after.strip_prefix('"') {
            out.push('"');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('\\') {
            out.push('\\');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('n') {
            out.push('\n');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('r') {
            out.push('\r');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('b') {
            out.push('\u{0008}');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('t') {
            out.push('\t');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('f') {
            out.push('\u{000C}');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix("x3C") {
            out.push('<');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix("u2028") {
            out.push('\u{2028}');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix("u2029") {
            out.push('\u{2029}');
            rest = stripped;
        } else {
            out.push('\\');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seroval_payload_matches_recorded_book_input() {
        let input = SerovalValue::Object(vec![
            (
                "slug".to_owned(),
                SerovalValue::String("juujika-no-rokunin".to_owned()),
            ),
            ("createView".to_owned(), SerovalValue::Bool(false)),
        ]);
        let expected = r#"{"t":{"t":10,"i":0,"p":{"k":["data"],"v":[{"t":10,"i":1,"p":{"k":["slug","createView"],"v":[{"t":1,"s":"juujika-no-rokunin"},{"t":2,"s":3}]},"o":0}]},"o":0},"f":127,"m":[]}"#;
        assert_eq!(seroval_payload(&input), expected);
    }

    #[test]
    fn serialize_and_deserialize_string_round_trip() {
        let original = "a\"b\\c\nd\re\u{0008}f\tg\u{000C}h<i>j\u{2028}k\u{2029}l";
        let encoded = serialize_string(original);
        assert_eq!(deserialize_string(&encoded), original);
        assert_eq!(deserialize_string(r"\\n"), r"\n");
    }

    #[test]
    fn server_fn_result_decodes_refs_and_not_found() {
        let root: Value = serde_json::json!({
            "t": 10,
            "p": {
                "k": ["result", "error"],
                "v": [
                    {
                        "t": 9,
                        "a": [
                            {"t": 1, "i": 5, "s": "hello\\x3Cworld"},
                            {"t": 4, "i": 5}
                        ]
                    },
                    {"t": 2, "s": 0}
                ]
            }
        });
        let result = server_fn_result(&root).unwrap().unwrap();
        assert_eq!(result, serde_json::json!(["hello<world", "hello<world"]));

        let not_found: Value = serde_json::json!({
            "t": 10,
            "p": {
                "k": ["result", "error"],
                "v": [
                    {"t": 2, "s": 0},
                    {"t": 10, "p": {"k": ["isNotFound"], "v": [{"t": 2, "s": 2}]}}
                ]
            }
        });
        assert_eq!(server_fn_result(&not_found).unwrap(), None);
    }
}
