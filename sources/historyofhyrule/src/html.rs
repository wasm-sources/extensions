use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[must_use]
pub(crate) fn normalise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    out
}

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    normalise(&el.text().collect::<String>()).trim().to_owned()
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

#[must_use]
pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[must_use]
pub(crate) fn path_segments(url: &Url) -> Vec<String> {
    url.path().split('/').skip(1).map(str::to_owned).collect()
}

pub(crate) fn closest<'a>(el: ElementRef<'a>, name: &str) -> Option<ElementRef<'a>> {
    if el.value().name() == name {
        return Some(el);
    }
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .find(|ancestor| ancestor.value().name() == name)
}

pub(crate) fn next_element_sibling(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    el.next_siblings().find_map(ElementRef::wrap)
}

#[must_use]
pub(crate) fn fields(el: ElementRef<'_>) -> Vec<(String, String)> {
    let mut fields: Vec<(String, Vec<String>)> = Vec::new();
    let mut node = el.first_child();
    while let Some(current) = node {
        if let Some(element) = ElementRef::wrap(current) {
            let text = jsoup_text(element);
            if element.value().name() == "strong" {
                let label = text
                    .strip_suffix(':')
                    .map_or_else(|| text.clone(), str::to_owned);
                fields.push((label.trim().to_owned(), Vec::new()));
            } else if let Some(last) = fields.last_mut() {
                last.1.push(text);
            }
        } else if let Node::Text(text) = current.value()
            && let Some(last) = fields.last_mut()
        {
            last.1.push(normalise(&text.text));
        }
        node = current.next_sibling();
    }
    fields
        .into_iter()
        .map(|(label, parts)| {
            let value = parts.concat();
            (
                label,
                value
                    .trim()
                    .strip_prefix(':')
                    .unwrap_or_else(|| value.trim())
                    .trim()
                    .to_owned(),
            )
        })
        .filter(|(label, value)| !label.is_empty() && !value.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_keeps_edge_spaces_but_collapses_runs() {
        assert_eq!(normalise("  a \n\t b  "), " a b ");
    }

    #[test]
    fn path_segments_keep_a_trailing_empty_segment() {
        let url = Url::parse("https://historyofhyrule.com/publications/x/").unwrap();
        assert_eq!(path_segments(&url), ["publications", "x", ""]);
        let url = Url::parse("https://historyofhyrule.com/").unwrap();
        assert_eq!(path_segments(&url), [""]);
    }

    #[test]
    fn fields_split_labels_from_values() {
        let doc = Html::parse_document(
            "<p><strong>Title:</strong> A <span>B</span><strong>Author:</strong> C</p>",
        );
        let sel = parse_selector("p").unwrap();
        let el = doc.select(&sel).next().unwrap();
        assert_eq!(
            fields(el),
            [
                ("Title".to_owned(), "A B".to_owned()),
                ("Author".to_owned(), "C".to_owned())
            ]
        );
    }
}
