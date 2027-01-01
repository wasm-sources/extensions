use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn first<'a>(
    document: &'a Html,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    Ok(document.select(&selector).next())
}

pub(crate) fn containing<'a>(
    document: &'a Html,
    css: &str,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    let needle = needle.to_lowercase();
    Ok(document
        .select(&selector)
        .find(|element| jsoup_text(*element).to_lowercase().contains(&needle)))
}

pub(crate) fn containing_in<'a>(
    element: ElementRef<'a>,
    css: &str,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    let needle = needle.to_lowercase();
    Ok(element
        .select(&selector)
        .find(|child| jsoup_text(*child).to_lowercase().contains(&needle)))
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = document.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containing_matches_the_normalised_text() {
        let document = Html::parse_document(
            "<p class='subtitle'>别名：秘密教学</p><p class='subtitle'>作者：美娜讚 &amp; 鋼鐵王</p>",
        );
        let element = containing(&document, "p.subtitle", "作者")
            .expect("selector")
            .expect("element");
        assert_eq!(jsoup_text(element), "作者：美娜讚 & 鋼鐵王");
    }
}
