use ext_common::api::SourceError;
use scraper::{Html, Selector};
use serde_json::Value;

pub(crate) fn extract_next_js(
    html: &str,
    predicate: &dyn Fn(&Value) -> bool,
) -> Result<Option<Value>, SourceError> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script#__NEXT_DATA__")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
    let Some(script) = doc.select(&selector).next() else {
        return Ok(None);
    };
    let data: String = script.text().collect();
    let Ok(root) = serde_json::from_str::<Value>(&data) else {
        return Ok(None);
    };
    let page_props = root
        .get("props")
        .and_then(|props| props.get("pageProps"))
        .cloned();
    if let Some(props) = &page_props
        && let Some(found) = find_value(props, predicate)
    {
        return Ok(Some(found));
    }
    Ok(find_value(&root, predicate))
}

fn find_value(payload: &Value, predicate: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if !payload.is_object() && !payload.is_array() {
        return None;
    }
    if predicate(payload) {
        return Some(payload.clone());
    }
    match payload {
        Value::Object(map) => map.values().find_map(|child| find_value(child, predicate)),
        Value::Array(items) => items.iter().find_map(|child| find_value(child, predicate)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}

pub(crate) fn has_fields(keys: &'static [&'static str]) -> impl Fn(&Value) -> bool {
    move |payload: &Value| {
        payload
            .as_object()
            .is_some_and(|object| keys.iter().all(|key| object.get(*key).is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_first_page_props_match() {
        let html = r#"<html><body><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"item":{"slug":"a"},"komikList":[]}}}</script></body></html>"#;
        let found = extract_next_js(html, &has_fields(&["item", "komikList"]))
            .unwrap()
            .unwrap();
        assert_eq!(*found.get("item").unwrap().get("slug").unwrap(), "a");
    }

    #[test]
    fn skips_pages_without_the_data_script() {
        let html = "<html><body><p>no data</p></body></html>";
        assert!(
            extract_next_js(html, &has_fields(&["item"]))
                .unwrap()
                .is_none()
        );
    }
}
