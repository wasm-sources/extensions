use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

const PUSH_MARKER: &str = "self.__next_f.push(";
const MAX_REF_DEPTH: usize = 64;

#[derive(Default)]
pub(crate) struct Payloads {
    rows: Vec<Value>,
    models: HashMap<String, Value>,
    chunks: HashMap<String, String>,
}

fn push_payload(data: &str) -> Option<(u64, String)> {
    let start = data.find(PUSH_MARKER)? + PUSH_MARKER.len();
    let rest = data[start..].trim_start();
    let (value, _) = json_at(rest, 0)?;
    let array = value.as_array()?;
    let kind = array.first()?.as_u64()?;
    let content = array.get(1)?.as_str()?.to_owned();
    Some((kind, content))
}

fn collect_stream(doc: &Html) -> String {
    let Ok(selector) = Selector::parse("script:not([src])") else {
        return String::new();
    };
    let mut stream = String::new();
    for script in doc.select(&selector) {
        let data = script.text().collect::<String>();
        if !data.contains(PUSH_MARKER) {
            continue;
        }
        let Some((kind, content)) = push_payload(&data) else {
            continue;
        };
        match kind {
            1 => stream.push_str(&content),
            3 => {
                if let Ok(bytes) = STANDARD.decode(content.as_bytes()) {
                    stream.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
            _ => {}
        }
    }
    stream
}

pub(crate) fn json_at(stream: &str, start: usize) -> Option<(Value, usize)> {
    let bytes = stream.as_bytes();
    if start >= bytes.len() {
        return None;
    }
    if !matches!(*bytes.get(start)?, b'{' | b'[') {
        let end = stream[start..]
            .find('\n')
            .map_or(bytes.len(), |offset| start + offset);
        let value = serde_json::from_str(&stream[start..end]).ok()?;
        return Some((value, end));
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut index = start;
    while index < bytes.len() {
        let byte = *bytes.get(index)?;
        index += 1;
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            match byte {
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let value = serde_json::from_str(&stream[start..index]).ok()?;
                    return Some((value, index));
                }
            }
            _ => {}
        }
    }
    None
}

fn skip_binary_chunk(stream: &str, start: usize) -> usize {
    let rest = &stream[start + 1..];
    let Some(comma) = rest.find(',') else {
        return stream.len();
    };
    let Ok(byte_len) = usize::from_str_radix(&rest[..comma], 16) else {
        return stream.len();
    };
    let content_start = start + 1 + comma + 1;
    let mut consumed = 0usize;
    for (offset, ch) in stream[content_start..].char_indices() {
        if consumed >= byte_len {
            return content_start + offset;
        }
        consumed += ch.len_utf8();
    }
    stream.len()
}

pub(crate) fn extract_stream(stream: &str) -> Payloads {
    let mut payloads = Payloads::default();
    let bytes = stream.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(colon) = stream[pos..].find(':') else {
            break;
        };
        let id_end = pos + colon;
        let id = &stream[pos..id_end];
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            pos += 1;
            continue;
        }
        pos = id_end + 1;
        if pos >= bytes.len() {
            break;
        }
        if bytes.get(pos) == Some(&b'T') {
            let content_start = pos + 1;
            let end = skip_binary_chunk(stream, pos);
            let mut content = stream[content_start..end].to_owned();
            if let Some(comma) = content.find(',') {
                content = content[comma + 1..].to_owned();
            }
            payloads.chunks.insert(id.to_owned(), content.clone());
            if let Ok(value) = serde_json::from_str::<Value>(&content) {
                payloads.rows.push(value);
            }
            pos = end;
            continue;
        }
        match json_at(stream, pos) {
            Some((value, end)) => {
                payloads.models.insert(id.to_owned(), value.clone());
                payloads.rows.push(value);
                pos = end;
            }
            None => pos += 1,
        }
    }
    payloads
}

pub(crate) fn extract_document(doc: &Html) -> Payloads {
    let stream = collect_stream(doc);
    if !stream.is_empty() {
        return extract_stream(&stream);
    }
    let Ok(selector) = Selector::parse("script#__NEXT_DATA__") else {
        return Payloads::default();
    };
    let Some(script) = doc.select(&selector).next() else {
        return Payloads::default();
    };
    let Ok(root) = serde_json::from_str::<Value>(&script.text().collect::<String>()) else {
        return Payloads::default();
    };
    let mut payloads = Payloads::default();
    if let Some(page_props) = root
        .get("props")
        .and_then(|props| props.get("pageProps"))
        .cloned()
    {
        payloads.rows.push(page_props);
    }
    payloads.rows.push(root);
    payloads
}

impl Payloads {
    #[must_use]
    pub(crate) fn find(&self, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
        for row in &self.rows {
            let resolved = self.resolve(row, 0);
            if let Some(found) = find_in(&resolved, predicate) {
                return Some(found);
            }
        }
        None
    }

    fn resolve(&self, value: &Value, depth: usize) -> Value {
        if depth > MAX_REF_DEPTH {
            return value.clone();
        }
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), self.resolve(item, depth + 1)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.resolve(item, depth + 1))
                    .collect(),
            ),
            Value::String(text) if text.starts_with('$') && text.len() >= 2 => self
                .resolve_ref(text, depth)
                .unwrap_or_else(|| value.clone()),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.clone(),
        }
    }

    fn resolve_ref(&self, text: &str, depth: usize) -> Option<Value> {
        if text == "$undefined" {
            return Some(Value::Null);
        }
        if matches!(text, "$Infinity" | "$-Infinity" | "$NaN" | "$-0") {
            return Some(Value::String(text[1..].to_owned()));
        }
        let rest = &text[1..];
        match rest.chars().next()? {
            '$' => Some(Value::String(rest.to_owned())),
            'D' | 'n' => Some(Value::String(rest[1..].to_owned())),
            'Q' => self.resolve_map(&rest[1..], depth),
            'W' => self.resolve_set(&rest[1..], depth),
            'L' | '@' => self.resolve_model(&rest[1..], depth),
            _ => self.resolve_model(rest, depth),
        }
    }

    fn resolve_map(&self, id: &str, depth: usize) -> Option<Value> {
        let entries = self.models.get(id)?.as_array()?;
        let mut map = Map::new();
        for entry in entries {
            let pair = entry.as_array()?;
            if pair.len() != 2 {
                continue;
            }
            let raw_key = pair.first()?;
            let key = raw_key
                .as_str()
                .map_or_else(|| raw_key.to_string(), str::to_owned);
            map.insert(key, self.resolve(pair.get(1)?, depth + 1));
        }
        Some(Value::Object(map))
    }

    fn resolve_set(&self, id: &str, depth: usize) -> Option<Value> {
        let values = self.models.get(id)?.as_array()?;
        Some(Value::Array(
            values
                .iter()
                .map(|item| self.resolve(item, depth + 1))
                .collect(),
        ))
    }

    fn resolve_model(&self, reference: &str, depth: usize) -> Option<Value> {
        let mut segments = reference.split(':');
        let id = segments.next()?;
        let mut value = match self.models.get(id) {
            Some(value) => value.clone(),
            None => Value::String(self.chunks.get(id)?.clone()),
        };
        for segment in segments {
            if matches!(&value, Value::String(text) if text.starts_with('$')) {
                value = self.resolve(&value, depth + 1);
            }
            value = walk_segment(&value, segment)?;
        }
        Some(self.resolve(&value, depth + 1))
    }
}

fn is_element_tuple(items: &[Value]) -> bool {
    items.len() >= 4 && items.first().and_then(Value::as_str) == Some("$")
}

fn walk_segment(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) if is_element_tuple(items) => match segment {
            "type" => items.get(1).cloned(),
            "key" => items.get(2).cloned(),
            "props" => items.get(3).cloned(),
            _ => segment
                .parse::<usize>()
                .ok()
                .and_then(|index| items.get(index).cloned()),
        },
        Value::Array(items) => segment
            .parse::<usize>()
            .ok()
            .and_then(|index| items.get(index).cloned()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

fn find_in(value: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    match value {
        Value::Object(map) => {
            if predicate(value) {
                return Some(value.clone());
            }
            map.values().find_map(|item| find_in(item, predicate))
        }
        Value::Array(items) => {
            if predicate(value) {
                return Some(value.clone());
            }
            items.iter().find_map(|item| find_in(item, predicate))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

pub(crate) fn has_keys(keys: &'static [&'static str]) -> impl Fn(&Value) -> bool {
    move |value: &Value| {
        value
            .as_object()
            .is_some_and(|object| keys.iter().all(|key| object.get(*key).is_some()))
    }
}

pub(crate) fn is_list_of(keys: &'static [&'static str]) -> impl Fn(&Value) -> bool {
    move |value: &Value| {
        value
            .as_array()
            .and_then(|items| items.first())
            .and_then(Value::as_object)
            .is_some_and(|object| keys.iter().all(|key| object.get(*key).is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_matched_row_and_resolves_references() {
        let stream = "0:{\"a\":\"$1\"}\n1:[{\"slug\":\"x\",\"tags\":[]}]\n";
        let payloads = extract_stream(stream);
        let found = payloads.find(&is_list_of(&["slug"])).unwrap();
        assert_eq!(*found.get(0).unwrap().get("slug").unwrap(), "x");
        let found = payloads.find(&has_keys(&["a"])).unwrap();
        assert_eq!(
            *found.get("a").unwrap().get(0).unwrap().get("slug").unwrap(),
            "x"
        );
    }

    #[test]
    fn reads_pushed_chunks_from_a_document() {
        let html = concat!(
            "<html><body><script>self.__next_f.push([1,\"0:{\\\"b\\\":1}\\n\"])</script>",
            "<script>self.__next_f.push([1,\"1:[{\\\"c\\\":2}]\"])</script></body></html>"
        );
        let doc = Html::parse_document(html);
        let payloads = extract_document(&doc);
        assert_eq!(
            *payloads
                .find(&is_list_of(&["c"]))
                .unwrap()
                .get(0)
                .unwrap()
                .get("c")
                .unwrap(),
            2
        );
        assert_eq!(
            *payloads.find(&has_keys(&["b"])).unwrap().get("b").unwrap(),
            1
        );
    }
}
