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

#[must_use]
pub(crate) fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(" ")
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
pub(crate) fn first_abs_url<'a>(
    base: &Url,
    mut elements: impl Iterator<Item = ElementRef<'a>>,
    attr: &str,
) -> String {
    elements
        .find(|element| element.attr(attr).is_some())
        .map_or_else(String::new, |element| abs_url(base, element, attr))
}

#[must_use]
pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), |parsed| parsed.path().to_owned())
}

#[must_use]
pub(crate) fn first_of_type<'a>(
    elements: impl Iterator<Item = ElementRef<'a>>,
    name: &str,
) -> Option<ElementRef<'a>> {
    elements
        .filter(|element| element.value().name() == name)
        .find(|element| {
            element
                .prev_siblings()
                .filter_map(ElementRef::wrap)
                .all(|sibling| sibling.value().name() != name)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_of_type_skips_later_siblings() {
        let doc =
            Html::parse_document("<div><p>a</p><article>1</article><article>2</article></div>");
        let sel = parse_selector("article").unwrap();
        let first = first_of_type(doc.select(&sel), "article").map(jsoup_text);
        assert_eq!(first.as_deref(), Some("1"));
    }

    #[test]
    fn strip_domain_keeps_only_the_path() {
        assert_eq!(
            strip_domain("https://thelibraryofohara.com/category/x/"),
            "/category/x/"
        );
        assert_eq!(strip_domain("/category/x/"), "/category/x/");
    }
}
