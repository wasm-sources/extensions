use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Value;

const PUSH: &str = "self.__next_f.push(";

#[derive(Deserialize)]
pub(crate) struct Reader {
    #[serde(rename = "galleryId")]
    pub gallery_id: String,
    pub pages: Vec<ReaderPage>,
    #[serde(rename = "imgDir")]
    pub img_dir: String,
    pub server: i64,
}

#[derive(Deserialize)]
pub(crate) struct ReaderPage {
    pub page: i64,
    pub ext: String,
}

fn pushes(script: &str, stream: &mut String) {
    let mut offset = 0;
    while let Some(found) = script[offset..].find(PUSH) {
        let start = offset + found + PUSH.len();
        offset = start;
        let rest = script[start..].trim_start();
        let mut deserializer = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        let Some(Ok(push)) = deserializer.next() else {
            continue;
        };
        offset = start + (script[start..].len() - rest.len()) + deserializer.byte_offset();
        let Some(items) = push.as_array() else {
            continue;
        };
        if items.first().and_then(Value::as_i64) == Some(1)
            && let Some(text) = items.get(1).and_then(Value::as_str)
        {
            stream.push_str(text);
        }
    }
}

fn find_reader(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(map) => {
            if ["galleryId", "pages", "imgDir", "server"]
                .iter()
                .all(|key| map.contains_key(*key))
            {
                return Some(value);
            }
            map.values().find_map(find_reader)
        }
        Value::Array(items) => items.iter().find_map(find_reader),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

pub(crate) fn extract_reader(document: &Html) -> Option<Reader> {
    let selector = Selector::parse("script").ok()?;
    let mut stream = String::new();
    for script in document.select(&selector) {
        if script.attr("src").is_some() {
            continue;
        }
        pushes(&script.text().collect::<String>(), &mut stream);
    }

    for line in stream.split('\n') {
        let Some((id, payload)) = line.split_once(':') else {
            continue;
        };
        if id.is_empty() || !id.chars().all(|ch| ch.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        if let Some(found) = find_reader(&value)
            && let Ok(reader) = serde_json::from_value::<Reader>(found.clone())
        {
            return Some(reader);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_reader_from_flight_pushes() {
        let html = concat!(
            r#"<html><body>"#,
            r#"<script>self.__next_f.push([1,"1a:{\"galleryId\":\"abc\",\"pages\":[{\"page\":1,\"ext\":\"jpg\"}],\"imgDir\":\"032\",\"server\":4}\n"])</script>"#,
            r#"</body></html>"#
        );

        let reader = extract_reader(&Html::parse_document(html));
        let reader = reader.expect("reader");
        assert_eq!(reader.gallery_id, "abc");
        assert_eq!(reader.img_dir, "032");
        assert_eq!(reader.server, 4);
        assert_eq!(reader.pages.len(), 1);
        assert_eq!(reader.pages.first().unwrap().page, 1);
        assert_eq!(reader.pages.first().unwrap().ext, "jpg");
    }

    #[test]
    fn ignores_documents_without_a_reader() {
        let html =
            r#"<html><body><script>self.__next_f.push([1,"3:{\"a\":1}\n"])</script></body></html>"#;
        assert!(extract_reader(&Html::parse_document(html)).is_none());
    }
}
