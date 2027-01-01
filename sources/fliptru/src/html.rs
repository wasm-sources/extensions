use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn normalize_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch == '\u{a0}' || ch.is_ascii_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

pub(crate) fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    normalize_whitespace(&raw)
}

pub(crate) fn attr_blank_to_none(element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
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

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element.attr(attr).map(str::trim).filter(|v| !v.is_empty()) else {
        return String::new();
    };
    if value.contains("://") {
        return value.to_owned();
    }
    base.join(value)
        .map_or_else(|_| value.to_owned(), Into::into)
}

pub(crate) fn css_url(style: &str) -> Option<String> {
    let start = style.find("url(")? + 4;
    let rest = &style[start..];
    let end = rest.find(')')?;
    let url = rest[..end].trim();
    if url.starts_with("http") {
        Some(url.to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_url_reads_the_background() {
        assert_eq!(
            css_url(
                "display: block; background:url(https://media.fliptru.com.br/a.png) no-repeat center;"
            ),
            Some("https://media.fliptru.com.br/a.png".to_owned())
        );
        assert_eq!(css_url("background:url(/relative.png)"), None);
        assert_eq!(
            css_url("background:url('https://media.fliptru.com.br/a.png') no-repeat"),
            None
        );
    }

    #[test]
    fn normalize_whitespace_collapses_runs() {
        assert_eq!(normalize_whitespace(" a \t b\n　c "), "a b 　c");
    }
}
