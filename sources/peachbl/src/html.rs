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

pub(crate) fn joined_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(", ")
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

fn absolute(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.contains("://") {
        return value.to_owned();
    }
    base.join(value)
        .map_or_else(|_| value.to_owned(), Into::into)
}

pub(crate) fn attr_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => Some(absolute(base, value)),
        _ => None,
    }
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    attr_url(base, element, attr).unwrap_or_default()
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return percent_encoding::percent_decode_str(raw_url)
            .decode_utf8_lossy()
            .into_owned();
    };
    let start = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let path_and_more = &rest[start..];
    let (path_and_query, _) = path_and_more.split_once('#').unwrap_or((path_and_more, ""));
    let (path, query) = path_and_query
        .split_once('?')
        .unwrap_or((path_and_query, ""));
    let mut out = percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .into_owned();
    if !query.is_empty() {
        out.push('?');
        out.push_str(&percent_encoding::percent_decode_str(query).decode_utf8_lossy());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_whitespace_collapses_runs() {
        assert_eq!(normalize_whitespace(" a \t b\n　c "), "a b 　c");
    }

    #[test]
    fn strip_domain_keeps_the_raw_path() {
        assert_eq!(
            strip_domain("https://peach-bl.com/webtoon/النحس/"),
            "/webtoon/النحس/"
        );
        assert_eq!(strip_domain("/webtoon/النحس/"), "/webtoon/النحس/");
    }

    #[test]
    fn absolute_keeps_absolute_urls_untouched() {
        let base = Url::parse("https://peach-bl.com/").unwrap();
        assert_eq!(
            absolute(&base, "https://peach-bl.com/webtoon/النحس/"),
            "https://peach-bl.com/webtoon/النحس/"
        );
        assert_eq!(
            absolute(&base, "/webtoon/x/"),
            "https://peach-bl.com/webtoon/x/"
        );
    }
}
