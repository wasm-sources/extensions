use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::Value;

const NEXT_DATA_SELECTOR: &str = "script#__NEXT_DATA__";

pub(crate) fn extract_next_data<T: DeserializeOwned>(html: &str, key: &str) -> Option<T> {
    let document = Html::parse_document(html);
    let selector = Selector::parse(NEXT_DATA_SELECTOR).ok()?;
    let data: String = document.select(&selector).next()?.text().collect();
    let root: Value = serde_json::from_str(&data).ok()?;
    let page_props = root.get("props").and_then(|props| props.get("pageProps"));
    let found = page_props
        .and_then(|props| find_object_with(props, key))
        .or_else(|| find_object_with(&root, key))?;
    serde_json::from_value(found.clone()).ok()
}

fn find_object_with<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map
            .get(key)
            .or_else(|| map.values().find_map(|child| find_object_with(child, key))),
        Value::Array(items) => items.iter().find_map(|child| find_object_with(child, key)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::extract_next_data;

    #[test]
    fn finds_a_key_under_page_props() {
        let html = r#"<html><body><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"ssrDetail":{"episodes":[{"alias":"n1"}]}}}}</script></body></html>"#;
        let found: Option<serde_json::Value> = extract_next_data(html, "ssrDetail");
        assert_eq!(
            found
                .unwrap()
                .get("episodes")
                .unwrap()
                .get(0)
                .unwrap()
                .get("alias")
                .unwrap()
                .as_str(),
            Some("n1")
        );
    }

    #[test]
    fn finds_a_key_nested_in_arrays() {
        let html = r#"<html><body><script id="__NEXT_DATA__">{"props":{"pageProps":{"rows":[[{"episodeData":{"result":null}}]]}}}</script></body></html>"#;
        let found: Option<serde_json::Value> = extract_next_data(html, "episodeData");
        assert!(found.unwrap().get("result").unwrap().is_null());
    }

    #[test]
    fn missing_key_or_script_gives_none() {
        let html = r#"<html><body><script id="__NEXT_DATA__">{"props":{"pageProps":{}}}</script></body></html>"#;
        let found: Option<serde_json::Value> = extract_next_data(html, "ssrDetail");
        assert!(found.is_none());
        let found: Option<serde_json::Value> = extract_next_data("<html></html>", "ssrDetail");
        assert!(found.is_none());
    }
}
