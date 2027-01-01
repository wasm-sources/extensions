use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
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

pub(crate) fn resolve_href(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.is_empty() {
        return String::new();
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    if href.contains("://") {
        return href.to_owned();
    }
    if href.starts_with('/') {
        if let Some(scheme_end) = base.find("://") {
            let rest = &base[scheme_end + 3..];
            let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            return format!("{}{href}", &base[..scheme_end + 3 + host_end]);
        }
        return href.to_owned();
    }
    let without_fragment = base.split('#').next().unwrap_or(base);
    if href.starts_with('?') {
        let path = without_fragment
            .split('?')
            .next()
            .unwrap_or(without_fragment);
        return format!("{path}{href}");
    }
    let guard = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let head = match guard.rfind('/') {
        Some(index) => &guard[..=index],
        None => guard,
    };
    format!("{head}{href}")
}

pub(crate) fn abs_url(base: &str, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_href(base, value),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return raw_url.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> String {
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&selector).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
    {
        return resolve_href(response_url, href);
    }
    response_url.to_owned()
}

pub(crate) fn closest<'a>(element: ElementRef<'a>, selector: &Selector) -> Option<ElementRef<'a>> {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|candidate| selector.matches(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_paths_keep_the_site_origin() {
        assert_eq!(
            resolve_href("https://animebbg.net/obras/?order=updated", "/obras/x.123/"),
            "https://animebbg.net/obras/x.123/"
        );
        assert_eq!(
            strip_domain("https://animebbg.net/obras/x.123/"),
            "/obras/x.123/"
        );
    }
}
