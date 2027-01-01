use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{Page, SourceError};
use regex::Regex;
use scraper::Html;

use crate::html::parse_selector;

pub(crate) fn parse_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let scripts = parse_selector("script")?;
    let script = doc
        .select(&scripts)
        .find(|script| {
            script
                .text()
                .collect::<String>()
                .to_lowercase()
                .contains("la =")
        })
        .ok_or_else(|| SourceError::Other("Could not find page data".to_owned()))?;
    let content: String = script.text().collect();
    let regex = Regex::new(r"la\s*=\s*'([A-Za-z0-9+/=]+)'")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let encoded = regex
        .captures(&content)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str())
        .ok_or_else(|| SourceError::Other("Could not extract base64 data".to_owned()))?;
    let decoded = STANDARD
        .decode(encoded)
        .map_err(|error| SourceError::Other(format!("base64: {error}")))?;
    let text =
        String::from_utf8(decoded).map_err(|error| SourceError::Other(format!("utf8: {error}")))?;
    Ok(text
        .split(',')
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url.to_owned()),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_page_list() {
        let doc = Html::parse_document(
            "<html><body><script>la = 'aHR0cHM6Ly9jZG4vMS5qcGcsaHR0cHM6Ly9jZG4vMi5qcGc='</script></body></html>",
        );
        let pages = parse_pages(&doc).expect("pages");
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://cdn/1.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://cdn/2.jpg")
        );
    }

    #[test]
    fn a_missing_script_is_an_error() {
        let doc = Html::parse_document("<html><body><p>nothing</p></body></html>");
        assert!(parse_pages(&doc).is_err());
    }
}
