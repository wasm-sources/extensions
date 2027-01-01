use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{Html, Selector};

static PAGES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"pages=(\[.*?])").ok());

pub(crate) fn parse_page_urls(content: &str) -> Result<Vec<String>, SourceError> {
    let document = Html::parse_document(&format!("<html><body>{content}</body></html>"));
    let selector = Selector::parse("script")
        .map_err(|error| SourceError::Other(format!("invalid selector: {error}")))?;
    let script = document
        .select(&selector)
        .find(|element| element.text().collect::<String>().contains("pages="))
        .ok_or_else(|| SourceError::Other("missing pages script".to_owned()))?;
    let data: String = script.text().collect();
    let regex = PAGES_RE
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid pages regex".to_owned()))?;
    let matched = regex
        .captures(&data)
        .and_then(|captures| captures.get(1))
        .ok_or_else(|| SourceError::Other("missing pages array".to_owned()))?;
    serde_json::from_str(matched.as_str())
        .map_err(|error| SourceError::Other(format!("invalid pages: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_pages_array_from_the_script() {
        let content = r#"<p><img src="a.jpg" /></p>
<script>pages=["https://h/1.jpg","https://h/2.jpg"];</script>"#;
        assert_eq!(
            parse_page_urls(content).expect("pages"),
            vec!["https://h/1.jpg".to_owned(), "https://h/2.jpg".to_owned()]
        );
    }

    #[test]
    fn a_missing_script_is_an_error() {
        assert!(parse_page_urls("<p>no script</p>").is_err());
    }
}
