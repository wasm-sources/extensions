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

pub(crate) fn text_or_null(element: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(element);
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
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

pub(crate) fn image_url(base: &Url, element: ElementRef<'_>) -> Option<String> {
    let data_src = abs_url(base, element, "data-src");
    if !data_src.is_empty() {
        return Some(data_src);
    }
    let src = abs_url(base, element, "src");
    if src.is_empty() { None } else { Some(src) }
}

pub(crate) fn slug(base: &Url, element: ElementRef<'_>) -> String {
    let href = abs_url(base, element, "href");
    Url::parse(&href).map_or_else(
        |_| String::new(),
        |parsed| {
            parsed
                .path_segments()
                .and_then(|mut segments| segments.nth(1))
                .unwrap_or_default()
                .to_owned()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_reads_the_second_path_segment() {
        let doc = Html::parse_document("<a href='/serie/secret-class/'>x</a>");
        let base = Url::parse("https://instahentai.com/").unwrap();
        let link = doc.select(&selector("a").unwrap()).next().unwrap();
        assert_eq!(slug(&base, link), "secret-class");
    }

    #[test]
    fn image_url_prefers_data_src() {
        let doc = Html::parse_document("<img data-src='/a.png' src='/b.png'>");
        let base = Url::parse("https://instahentai.com/").unwrap();
        let image = doc.select(&selector("img").unwrap()).next().unwrap();
        assert_eq!(
            image_url(&base, image),
            Some("https://instahentai.com/a.png".to_owned())
        );
    }

    #[test]
    fn normalize_whitespace_collapses_runs() {
        assert_eq!(normalize_whitespace(" a \t b\n　c "), "a b 　c");
    }
}
