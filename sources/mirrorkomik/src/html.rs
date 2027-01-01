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

pub(crate) fn attr_or_null(element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn image_url(base: &Url, element: ElementRef<'_>) -> Option<String> {
    if let Some(data_src) = attr_or_null(element, "data-src") {
        return Some(resolve(base, &data_src));
    }
    attr_or_null(element, "src").map(|src| resolve(base, &src))
}

pub(crate) fn resolve(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.contains("://") {
        return value.to_owned();
    }
    base.join(value)
        .map_or_else(|_| value.to_owned(), Into::into)
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .attr(attr)
        .map_or_else(String::new, |value| resolve(base, value))
}

pub(crate) fn manga_path(raw_url: &str) -> String {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return raw_url.to_owned();
    };
    let segments: Vec<&str> = parsed.path_segments().map_or_default(Iterator::collect);
    let [kind, slug, ..] = segments.as_slice() else {
        return raw_url.to_owned();
    };
    format!("/{}/{slug}", kind.to_lowercase())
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

pub(crate) fn base_url() -> Result<Url, SourceError> {
    Url::parse(crate::BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_path_keeps_the_lowercased_type() {
        assert_eq!(
            manga_path("https://mirrorkomik.info/Manhua/Puncak-Beladiri"),
            "/manhua/Puncak-Beladiri"
        );
    }

    #[test]
    fn image_url_prefers_data_src() {
        let doc = Html::parse_document("<img data-src='/a.png' src='/b.png'>");
        let base = Url::parse("https://mirrorkomik.info/").unwrap();
        let image = doc.select(&selector("img").unwrap()).next().unwrap();
        assert_eq!(
            image_url(&base, image),
            Some("https://mirrorkomik.info/a.png".to_owned())
        );
    }

    #[test]
    fn strip_domain_drops_the_host() {
        assert_eq!(
            strip_domain("https://mirrorkomik.info/chapter/x-1"),
            "/chapter/x-1"
        );
    }
}
