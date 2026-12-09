use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use serde_json::Value;

static COMMENT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^\s*//.*$").ok());
static CHAPTER_PAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)window\.CHAPTER_PAGES\s*=\s*(\{.*?\});").ok());

pub fn strip_comments(input: &str) -> String {
    COMMENT_RE.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    )
}

#[must_use]
pub fn after<'a>(input: &'a str, needle: &str) -> &'a str {
    input.split_once(needle).map_or(input, |(_, rest)| rest)
}

#[must_use]
pub fn after_last<'a>(input: &'a str, needle: &str) -> &'a str {
    input
        .rfind(needle)
        .map_or(input, |index| &input[index + needle.len()..])
}

#[must_use]
pub fn before_last<'a>(input: &'a str, needle: &str) -> &'a str {
    input.rfind(needle).map_or(input, |index| &input[..index])
}

#[must_use]
pub fn quote_unquoted_keys(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 64);
    let mut index = 0;
    let mut in_string = false;
    while index < chars.len() {
        let current = chars[index];
        if in_string {
            out.push(current);
            if current == '\\' && index + 1 < chars.len() {
                out.push(chars[index + 1]);
                index += 2;
                continue;
            }
            if current == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if current == '"' {
            in_string = true;
            out.push(current);
            index += 1;
        } else if current.is_alphanumeric() || current == '_' {
            let mut end = index;
            while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let mut next = end;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            if next < chars.len() && chars[next] == ':' {
                out.push('"');
                out.extend(&chars[index..end]);
                out.push_str("\":");
                index = next + 1;
            } else {
                out.extend(&chars[index..end]);
                index = end;
            }
        } else {
            out.push(current);
            index += 1;
        }
    }
    out
}

pub fn series_json(body: &str) -> Result<Value, SourceError> {
    let stripped = strip_comments(body);
    let payload = before_last(after(&stripped, "window.SERIES ="), ";");
    serde_json::from_str(&quote_unquoted_keys(payload))
        .map_err(|error| SourceError::Other(error.to_string()))
}

pub fn chapter_index(body: &str) -> Result<Value, SourceError> {
    let extracted = before_last(before_last(after(body, "return expand("), "})();"), ");");
    serde_json::from_str(extracted).map_err(|error| SourceError::Other(error.to_string()))
}

pub fn chapter_page_files(
    body: &str,
) -> Result<std::collections::HashMap<String, String>, SourceError> {
    let Some(re) = CHAPTER_PAGES_RE.as_ref() else {
        return Ok(std::collections::HashMap::new());
    };
    let Some(captures) = re.captures(body) else {
        return Ok(std::collections::HashMap::new());
    };
    let Some(json) = captures.get(1) else {
        return Ok(std::collections::HashMap::new());
    };
    serde_json::from_str(json.as_str()).map_err(|error| SourceError::Other(error.to_string()))
}

pub fn page_file_json(body: &str) -> Result<Value, SourceError> {
    let payload = before_last(after_last(body, "="), ";");
    serde_json::from_str(payload).map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquoted_keys_are_quoted_outside_strings() {
        let raw = r#"{ id: "A: b", type: "manga", nested:{x:1}, keep: [1, 2] }"#;
        let quoted = quote_unquoted_keys(raw);
        let parsed: Value = serde_json::from_str(&quoted).unwrap_or(Value::Null);
        assert_eq!(parsed["id"], "A: b");
        assert_eq!(parsed["nested"]["x"], 1);
    }

    #[test]
    fn series_payload_is_extracted_and_parsed() {
        let body = "// comment\nwindow.SERIES = [\n { id: \"One\", title: \"One\" }\n];\n// tail";
        let parsed = series_json(body).unwrap_or(Value::Null);
        assert_eq!(parsed[0]["id"], "One");
        assert!(strip_comments(body).starts_with("\nwindow.SERIES"));
        assert_eq!(before_last("a);b);c", ");"), "a);b");
        assert_eq!(after("x = 1", "= "), "1");
    }
}
