use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn select_first<'a>(
    doc: &'a Html,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(doc.select(&selector).next())
}

pub(crate) fn select_all<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(doc.select(&selector).collect())
}

pub(crate) fn child_first<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(element.select(&selector).next())
}

pub(crate) fn child_all<'a>(
    element: ElementRef<'a>,
    css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let selector = selector(css)?;
    Ok(element.select(&selector).collect())
}

#[must_use]
pub(crate) fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[must_use]
pub(crate) fn text_or(element: Option<ElementRef<'_>>, fallback: &str) -> String {
    element.map_or_else(|| fallback.to_owned(), text)
}

#[must_use]
pub(crate) fn attr(element: ElementRef<'_>, name: &str) -> String {
    element.attr(name).unwrap_or_default().to_owned()
}

#[must_use]
pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, name: &str) -> String {
    let raw = element.attr(name).map_or_default(str::trim);
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw)
        .map_or_else(|_| String::new(), |url| url.to_string())
}

#[must_use]
pub(crate) fn path_of(base: &Url, raw: &str) -> String {
    let Ok(url) = base.join(raw) else {
        return raw.to_owned();
    };
    let mut path = url.path().to_owned();
    if let Some(query) = url.query() {
        path.push('?');
        path.push_str(query);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_collapses_whitespace_like_jsoup() {
        let doc = Html::parse_document("<div class='x'> a\n  b <span>c</span> </div>");
        let element = select_first(&doc, ".x").unwrap().unwrap();
        assert_eq!(text(element), "a b c");
    }

    #[test]
    fn path_of_keeps_the_request_path_and_query() {
        let base = Url::parse("https://example.com/map").unwrap();
        assert_eq!(
            path_of(&base, "/comics/series/x?page=2"),
            "/comics/series/x?page=2"
        );
        assert_eq!(path_of(&base, "comics/series/y"), "/comics/series/y");
    }
}
