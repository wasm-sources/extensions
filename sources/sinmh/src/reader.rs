use ext_common::api::{Page, SourceError};
use scraper::Html;

use crate::html::css;

pub(crate) struct ProgressiveParser<'a> {
    text: &'a str,
    start: usize,
}

impl<'a> ProgressiveParser<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text, start: 0 }
    }

    pub(crate) fn between(&mut self, left: &str, right: &str) -> &'a str {
        let rest = self.text.get(self.start..).unwrap_or_default();
        let Some(open) = rest.find(left) else {
            return "";
        };
        let from = self.start + open + left.len();
        let Some(close) = self.text.get(from..).and_then(|tail| tail.find(right)) else {
            return "";
        };
        let to = from + close;
        self.start = to + right.len();
        self.text.get(from..to).unwrap_or_default()
    }
}

pub(crate) fn pages(document: &Html, image_host: &str) -> Result<Vec<Page>, SourceError> {
    let Some(script) = document.select(&css("body > script")?).next() else {
        return Ok(Vec::new());
    };
    let text: String = script.text().collect();
    let mut parser = ProgressiveParser::new(&text);
    let images = parser.between("chapterImages = ", ";");
    if images.len() <= 2 {
        return Ok(Vec::new());
    }
    let path = parser.between("chapterPath = \"", "\";");
    Ok(parse_images(images)
        .into_iter()
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(resolve(image_host, path, &image)),
            music_key: None,
        })
        .collect())
}

fn parse_images(images: &str) -> Vec<String> {
    if images.len() <= 4 {
        return Vec::new();
    }
    images
        .get(2..images.len() - 2)
        .unwrap_or_default()
        .replace("\\/", "/")
        .split("\",\"")
        .map(str::to_owned)
        .collect()
}

fn resolve(host: &str, path: &str, image: &str) -> String {
    if image.starts_with("https://") {
        image.to_owned()
    } else if image.starts_with('/') {
        format!("{host}{image}")
    } else {
        format!("{host}/{path}{image}")
    }
}

pub(crate) fn image_host_from_config(script: &str) -> String {
    let marker = "resHost:";
    script
        .match_indices(marker)
        .find_map(|(start, _)| script.get(start + marker.len()..).and_then(domain_after))
        .unwrap_or_default()
}

fn domain_after(body: &str) -> Option<String> {
    let first = body.chars().next()?;
    if first == '\n' {
        return None;
    }
    let mut offset = first.len_utf8();
    while let Some(tail) = body.get(offset..) {
        if let Some(domain) = quoted_domain(tail) {
            return Some(domain);
        }
        let next = tail.chars().next()?;
        if next == '\n' {
            return None;
        }
        offset += next.len_utf8();
    }
    None
}

fn quoted_domain(tail: &str) -> Option<String> {
    let tail = tail.strip_prefix('"').unwrap_or(tail);
    let tail = tail.strip_prefix("domain")?;
    let tail = tail.strip_prefix('"').unwrap_or(tail);
    let tail = tail.strip_prefix(":[\"")?;
    let end = tail.find('"')?;
    (end > 0).then(|| tail.get(..end).unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::{ProgressiveParser, image_host_from_config};

    #[test]
    fn reads_first_image_domain() {
        let script = r#"resHost: [{"name":"自动选择","domain":["https://fm.haotuyk.top"]}]"#;
        assert_eq!(image_host_from_config(script), "https://fm.haotuyk.top");
    }

    #[test]
    fn scans_sequential_markers() {
        let mut parser = ProgressiveParser::new(r#"a = [1]; b = "x";"#);
        assert_eq!(parser.between("a = ", ";"), "[1]");
        assert_eq!(parser.between("b = \"", "\";"), "x");
        assert_eq!(parser.between("c = ", ";"), "");
    }
}
