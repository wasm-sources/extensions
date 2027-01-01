use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn text_or_none(element: Option<ElementRef<'_>>) -> Option<String> {
    element.map(jsoup_text).filter(|text| !text.is_empty())
}

pub(crate) fn own_text_or_none(element: Option<ElementRef<'_>>) -> Option<String> {
    element.map(own_text).filter(|text| !text.is_empty())
}

pub(crate) fn info_text(element: Option<ElementRef<'_>>) -> Option<String> {
    text_or_none(element).filter(|text| text != "-")
}

pub(crate) fn attr_or_none(element: Option<ElementRef<'_>>, attribute: &str) -> Option<String> {
    element
        .and_then(|element| element.attr(attribute))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    if (value.starts_with("http://") || value.starts_with("https://")) && Url::parse(value).is_ok()
    {
        return value.to_owned();
    }
    if value.starts_with("//") {
        let with_scheme = format!("{}:{value}", base.scheme());
        if Url::parse(&with_scheme).is_ok() {
            return with_scheme;
        }
    }
    base.join(value).map_or_default(Into::into)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map_or_else(String::new, |value| resolve_url(base, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_helpers_normalize_whitespace() -> Result<(), SourceError> {
        let doc =
            Html::parse_fragment("<div class=\"a\">  Murim is On-Air! <span>other</span></div>");
        let selector = parse_selector("div.a")?;
        let element = doc
            .select(&selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing".to_owned()))?;
        assert_eq!(jsoup_text(element), "Murim is On-Air! other");
        assert_eq!(own_text(element), "Murim is On-Air!");
        Ok(())
    }

    #[test]
    fn info_text_drops_placeholder_values() -> Result<(), SourceError> {
        let doc = Html::parse_fragment("<div class=\"s\"> - </div>");
        let selector = parse_selector("div.s")?;
        assert_eq!(info_text(doc.select(&selector).next()), None);
        assert_eq!(info_text(None), None);
        Ok(())
    }
}
