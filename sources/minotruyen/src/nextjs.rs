use base64::Engine as _;
use serde_json::Value;

use crate::dto::ReaderChapter;

pub(crate) fn extract_reader(html: &str) -> Option<ReaderChapter> {
    let stream = flight_stream(html);
    let mut position = 0;
    while position < stream.len() {
        let Some(colon) = stream[position..].find(':').map(|index| position + index) else {
            break;
        };
        let id = &stream[position..colon];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            position += 1;
            continue;
        }
        let start = colon + 1;
        if stream[start..].starts_with('T') {
            position = start + 1;
            continue;
        }
        let (value, end) = parse_json_at(&stream, start);
        if let Some(value) = value
            && let Some(reader) = find_reader(&value)
        {
            return Some(reader);
        }
        position = end;
    }
    None
}

fn flight_stream(html: &str) -> String {
    let mut stream = String::new();
    let mut rest = html;
    while let Some(index) = rest.find("self.__next_f.push(") {
        let after = &rest[index + "self.__next_f.push(".len()..];
        let Some(end) = bracket_end(after) else {
            break;
        };
        if let Ok(Value::Array(push)) = serde_json::from_str::<Value>(&after[..=end]) {
            match (
                push.first().and_then(Value::as_i64),
                push.get(1).and_then(Value::as_str),
            ) {
                (Some(1), Some(content)) => stream.push_str(content),
                (Some(3), Some(encoded)) => {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                        stream.push_str(&String::from_utf8_lossy(&bytes));
                    }
                }
                _ => {}
            }
        }
        rest = &after[end + 1..];
    }
    stream
}

fn bracket_end(text: &str) -> Option<usize> {
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escape = false;
    for (index, character) in text.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if in_string {
            if character == '\\' {
                escape = true;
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
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    if start >= body.len() {
        return (None, start);
    }
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escape = false;
    for (offset, character) in body[start..].char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if in_string {
            if character == '\\' {
                escape = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }
        match character {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    let end = start + offset + character.len_utf8();
                    let value = serde_json::from_str(&body[start..end]).ok();
                    return (value, end);
                }
            }
            _ => {}
        }
    }
    (None, body.len())
}

fn find_reader(value: &Value) -> Option<ReaderChapter> {
    match value {
        Value::Object(map) => {
            if map.contains_key("chapterId")
                && map.contains_key("images")
                && let Ok(reader) = serde_json::from_value::<ReaderChapter>(value.clone())
            {
                return Some(reader);
            }
            map.values().find_map(find_reader)
        }
        Value::Array(items) => items.iter().find_map(find_reader),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_data_is_found_inside_an_flight_row() {
        let payload = r#"d:["$","div",null,{"chapter":{"chapterId":42,"images":[{"order":0,"servers":[{"imageUrl":"https://a/1.jpg","drmData":null}]}]}}]"#;
        let encoded = serde_json::to_string(payload).unwrap();
        let html = format!("<script>self.__next_f.push([1,{encoded}])</script>");
        let reader = extract_reader(&html).unwrap();
        assert_eq!(reader.chapter_id, 42);
        assert_eq!(
            reader
                .images
                .first()
                .unwrap()
                .servers
                .first()
                .unwrap()
                .image_url,
            "https://a/1.jpg"
        );
    }

    #[test]
    fn other_rows_are_skipped() {
        let html = "<script>self.__next_f.push([1,\"1:\\\"$Sreact.fragment\\\"\\n\"])</script>";
        assert!(extract_reader(html).is_none());
    }
}
