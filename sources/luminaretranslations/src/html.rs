use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn base_url(base: &str) -> Result<Url, SourceError> {
    Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn absolute(base: &Url, value: &str) -> Option<String> {
    base.join(value).ok().map(String::from)
}

pub(crate) fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    normalize(&element.text().collect::<String>())
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.to_string()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

pub(crate) fn first_text(
    element: ElementRef<'_>,
    css: &str,
) -> Result<Option<String>, SourceError> {
    Ok(element.select(&selector(css)?).next().map(jsoup_text))
}

pub(crate) fn largest_image(image: ElementRef<'_>, base: &Url) -> Option<String> {
    let from_srcset = image.value().attr("srcset").and_then(largest_candidate);
    from_srcset.or_else(|| {
        image
            .value()
            .attr("src")
            .and_then(|src| absolute(base, src))
    })
}

fn largest_candidate(srcset: &str) -> Option<String> {
    let mut best: Option<(i64, &str)> = None;
    for candidate in srcset.split(',') {
        let mut parts = candidate.trim().split(' ');
        let url = parts.next().unwrap_or_default();
        let width = parts
            .next()
            .and_then(|width| width.trim_end_matches('w').parse::<i64>().ok())
            .unwrap_or(0);
        if best.is_none_or(|(current, _)| width > current) {
            best = Some((width, url));
        }
    }
    best.map(|(_, url)| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_candidate_prefers_the_widest_and_keeps_the_first_on_ties() {
        let srcset = "a.webp 300w, b.webp 768w, c.webp 768w";
        assert_eq!(largest_candidate(srcset).as_deref(), Some("b.webp"));
    }

    #[test]
    fn largest_candidate_accepts_a_single_entry_without_width() {
        assert_eq!(largest_candidate("only.webp").as_deref(), Some("only.webp"));
    }

    #[test]
    fn normalize_collapses_whitespace() {
        assert_eq!(normalize("  Chapter \n 36  "), "Chapter 36");
    }
}
