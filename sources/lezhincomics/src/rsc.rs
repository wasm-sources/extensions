use serde_json::Value;

pub(crate) fn find_object_with_key(body: &str, key: &str) -> Option<Value> {
    for payload in payloads(body) {
        if let Some(found) = search(&payload, key) {
            return Some(found);
        }
    }
    None
}

fn search(element: &Value, key: &str) -> Option<Value> {
    match element {
        Value::Object(map) => {
            if let Some(value) = map.get(key)
                && value.is_object()
            {
                return Some(value.clone());
            }
            map.values().find_map(|value| search(value, key))
        }
        Value::Array(items) => items.iter().find_map(|item| search(item, key)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn payloads(body: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let Some(offset) = body[pos..].find(':') else {
            break;
        };
        let colon = pos + offset;
        let id = &body[pos..colon];
        if id.is_empty() || !id.chars().all(|ch| ch.is_ascii_hexdigit()) {
            pos += 1;
            continue;
        }
        pos = colon + 1;
        if pos >= body.len() {
            break;
        }
        if body.as_bytes().get(pos) == Some(&b'T') {
            let Some(next) = skip_binary_chunk(body, pos + 1) else {
                break;
            };
            pos = next;
            continue;
        }
        let (value, end) = parse_json_at(body, pos);
        if let Some(value) = value {
            out.push(value);
        }
        pos = end;
    }
    out
}

fn skip_binary_chunk(body: &str, start: usize) -> Option<usize> {
    let rest = body.get(start..)?;
    let comma = rest.find(',')?;
    let byte_len = usize::from_str_radix(&rest[..comma], 16).ok()?;
    let mut consumed = 0;
    let mut pos = start + comma + 1;
    while consumed < byte_len {
        let ch = body.get(pos..)?.chars().next()?;
        consumed += ch.len_utf8();
        pos += ch.len_utf8();
    }
    Some(pos)
}

fn parse_json_at(body: &str, start: usize) -> (Option<Value>, usize) {
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in body.get(start..).unwrap_or_default().char_indices() {
        let index = start + offset;
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            match ch {
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return (parse(&body[start..=index]), index + 1);
                }
            }
            _ => {
                if depth == 0 && ch.is_whitespace() {
                    return (parse(&body[start..index]), index);
                }
            }
        }
    }
    (None, body.len())
}

fn parse(slice: &str) -> Option<Value> {
    serde_json::from_str(slice).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_the_object_holding_the_key_at_any_depth() {
        let body = concat!(
            "3:I[4707,[],\"\"]\n",
            "2:[\"$\",\"div\",null,{\"className\":\"x\",\"children\":[\"$\",\"$L16\",null,{\"data\":{\"a\":1},\"isAuth\":false}]}]\n",
        );
        assert_eq!(find_object_with_key(body, "data"), Some(json!({"a": 1})));
    }

    #[test]
    fn ignores_a_non_object_value_but_keeps_searching() {
        let body = "1:{\"data\":{},\"nested\":[{\"x\":{\"y\":2}}]}\n";
        assert_eq!(find_object_with_key(body, "x"), Some(json!({"y": 2})));
        assert_eq!(find_object_with_key("1:{\"data\":\"text\"}", "data"), None);
    }

    #[test]
    fn skips_binary_chunks_by_byte_length() {
        let body = "1:Ta,{\"key\":{\"k\":1}}\n2:{\"key\":{\"k\":2}}\n";
        assert_eq!(find_object_with_key(body, "key"), Some(json!({"k": 2})));
    }
}
