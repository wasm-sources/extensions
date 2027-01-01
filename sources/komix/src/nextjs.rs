use ext_common::api::SourceError;
use scraper::{Html, Selector};
use serde_json::Value;

const PUSH_MARKER: &str = "self.__next_f.push(";

pub(crate) fn extract_reader_payload(html: &str) -> Result<Option<Value>, SourceError> {
    let doc = Html::parse_document(html);
    let scripts = Selector::parse("script")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
    let mut stream = String::new();
    for script in doc.select(&scripts) {
        let data: String = script.text().collect();
        if data.contains(PUSH_MARKER) {
            collect_pushes(&data, &mut stream);
        }
    }
    Ok(find_in_stream(&stream))
}

fn collect_pushes(script: &str, stream: &mut String) {
    let mut rest = script;
    while let Some(index) = rest.find(PUSH_MARKER) {
        let after = &rest[index + PUSH_MARKER.len()..];
        let Some(end) = balanced_end(after) else {
            return;
        };
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&after[..=end])
            && items.first().and_then(Value::as_i64) == Some(1)
            && let Some(Value::String(chunk)) = items.get(1)
        {
            stream.push_str(chunk);
        }
        rest = &after[end + 1..];
    }
}

fn balanced_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate() {
        let character = char::from(*byte);
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }
        match character {
            '"' => in_string = true,
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_in_stream(stream: &str) -> Option<Value> {
    let bytes = stream.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let Some(colon) = stream[pos..].find(':').map(|offset| pos + offset) else {
            break;
        };
        let id = &stream[pos..colon];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            pos += 1;
            continue;
        }
        pos = colon + 1;
        if pos >= bytes.len() {
            break;
        }
        if *bytes.get(pos)? == b'T' {
            let Some((content, next)) = text_chunk(stream, pos) else {
                break;
            };
            pos = next;
            if let Ok(value) = serde_json::from_str::<Value>(content)
                && let Some(found) = find_reader_object(&value)
            {
                return Some(found);
            }
            continue;
        }
        let (value, end) = parse_json_at(stream, pos);
        pos = end.max(pos + 1);
        if let Some(value) = value
            && let Some(found) = find_reader_object(&value)
        {
            return Some(found);
        }
    }
    None
}

fn text_chunk(stream: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = stream.as_bytes();
    let after = start + 1;
    let comma = stream[after..].find(',').map(|offset| after + offset)?;
    let byte_len = usize::from_str_radix(&stream[after..comma], 16).ok()?;
    let content_start = comma + 1;
    let mut consumed = 0_usize;
    let mut end = content_start;
    for (offset, character) in stream[content_start..].char_indices() {
        if consumed >= byte_len {
            break;
        }
        consumed += character.len_utf8();
        end = content_start + offset + character.len_utf8();
    }
    if end > bytes.len() {
        return None;
    }
    Some((&stream[content_start..end], end))
}

fn parse_json_at(stream: &str, pos: usize) -> (Option<Value>, usize) {
    let bytes = stream.as_bytes();
    let mut start = pos;
    while start < bytes.len() && bytes.get(start).is_some_and(u8::is_ascii_whitespace) {
        start += 1;
    }
    let Some(&byte) = bytes.get(start) else {
        return (None, bytes.len());
    };
    match char::from(byte) {
        '[' | '{' => {
            let mut depth = 0_i32;
            let mut in_string = false;
            let mut escaped = false;
            for (index, byte) in bytes.iter().enumerate().skip(start) {
                let character = char::from(*byte);
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if character == '\\' {
                        escaped = true;
                    } else if character == '"' {
                        in_string = false;
                    }
                    continue;
                }
                match character {
                    '"' => in_string = true,
                    '[' | '{' => depth += 1,
                    ']' | '}' => {
                        depth -= 1;
                        if depth == 0 {
                            let end = index + 1;
                            return (serde_json::from_str(&stream[start..end]).ok(), end);
                        }
                    }
                    _ => {}
                }
            }
            (None, bytes.len())
        }
        '"' => {
            let mut escaped = false;
            for (index, byte) in bytes.iter().enumerate().skip(start + 1) {
                let character = char::from(*byte);
                if escaped {
                    escaped = false;
                } else if character == '\\' {
                    escaped = true;
                } else if character == '"' {
                    let end = index + 1;
                    return (serde_json::from_str(&stream[start..end]).ok(), end);
                }
            }
            (None, bytes.len())
        }
        _ => {
            let mut end = start;
            while bytes
                .get(end)
                .is_some_and(|byte| !matches!(byte, b',' | b'\n'))
            {
                end += 1;
            }
            let text = stream[start..end].trim();
            (serde_json::from_str::<Value>(text).ok(), end)
        }
    }
}

fn find_reader_object(value: &Value) -> Option<Value> {
    if let Value::Object(map) = value
        && map.contains_key("manga")
        && map.get("chapter").is_some_and(Value::is_object)
    {
        return Some(value.clone());
    }
    match value {
        Value::Object(map) => map.values().find_map(find_reader_object),
        Value::Array(items) => items.iter().find_map(find_reader_object),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_are_joined_and_rows_parsed() {
        let html = concat!(
            "<html><body>",
            "<script>self.__next_f.push([1,\"a:[{\\\"chapter\\\":{\\\"pages\\\":[{\\\"enc\\\":\\\"x\\\"}]},\\\"manga\\\":{}}]\"])</script>",
            "</body></html>"
        );
        let value = extract_reader_payload(html).unwrap().unwrap();
        assert!(value.get("manga").is_some());
        let pages = value
            .get("chapter")
            .and_then(|chapter| chapter.get("pages"))
            .and_then(Value::as_array)
            .unwrap();
        assert_eq!(pages.len(), 1);
    }

    #[test]
    fn text_chunks_use_byte_lengths() {
        let stream = "0:T7,{\"a\":1}after";
        let (content, next) = text_chunk(stream, 2).unwrap();
        assert_eq!(content, "{\"a\":1}");
        assert_eq!(&stream[next..], "after");
    }
}
