use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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
    let Some(value) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

#[must_use]
pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), |parsed| parsed.path().to_owned())
}

pub(crate) fn element_children(el: ElementRef<'_>) -> impl Iterator<Item = ElementRef<'_>> {
    let mut node = el.first_child();
    std::iter::from_fn(move || {
        while let Some(current) = node {
            node = current.next_sibling();
            if let Some(element) = ElementRef::wrap(current) {
                return Some(element);
            }
        }
        None
    })
}

#[must_use]
pub(crate) fn child<'a>(el: ElementRef<'a>, name: &str) -> Option<ElementRef<'a>> {
    element_children(el).find(|candidate| candidate.value().name() == name)
}

#[must_use]
pub(crate) fn has_class(el: ElementRef<'_>, class: &str) -> bool {
    el.attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_domain_keeps_only_the_path() {
        assert_eq!(
            strip_domain("https://wporncomics.com/comix1/example/"),
            "/comix1/example/"
        );
        assert_eq!(strip_domain("/comix1/example/"), "/comix1/example/");
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let doc = Html::parse_document("<h1> a\n <span> b </span></h1>");
        let sel = parse_selector("h1").unwrap();
        assert_eq!(jsoup_text(doc.select(&sel).next().unwrap()), "a b");
    }
}
