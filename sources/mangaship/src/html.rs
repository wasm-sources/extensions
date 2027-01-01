use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(els: impl Iterator<Item = ElementRef<'a>>) -> String {
    els.map(jsoup_text).collect::<Vec<_>>().join(" ")
}

fn origin(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")?;
    let rest = &url[scheme_end + 3..];
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&url[..scheme_end + 3 + host_end])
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
        return match origin(base) {
            Some(prefix) => format!("{prefix}{href}"),
            None => href.to_owned(),
        };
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

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<String, SourceError> {
    if Url::parse(response_url).is_err() {
        return Err(SourceError::Other(format!("invalid url {response_url}")));
    }
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&selector).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
    {
        return Ok(resolve_href(response_url, href));
    }
    Ok(response_url.to_owned())
}

pub(crate) fn abs_url(base: &str, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_href(base, value),
        _ => String::new(),
    }
}

pub(crate) fn attr_or_null(el: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = el.attr(attr)?.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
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

pub(crate) fn url_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'*' | b'_' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(
                    char::from_digit(u32::from(byte >> 4), 16)
                        .unwrap_or('0')
                        .to_ascii_uppercase(),
                );
                out.push(
                    char::from_digit(u32::from(byte & 0x0F), 16)
                        .unwrap_or('0')
                        .to_ascii_uppercase(),
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encode_matches_java_url_encoder() {
        assert_eq!(url_encode("abc"), "abc");
        assert_eq!(url_encode("a b"), "a+b");
        assert_eq!(url_encode("+/="), "%2B%2F%3D");
        assert_eq!(url_encode("-._*"), "-._*");
    }

    #[test]
    fn resolve_href_keeps_non_ascii_paths_verbatim() {
        assert_eq!(
            resolve_href(
                "https://mangabahcesi.com/Tr/Search?x=1",
                "/Tr/Manga/there’s/"
            ),
            "https://mangabahcesi.com/Tr/Manga/there’s/"
        );
        assert_eq!(
            resolve_href("https://mangabahcesi.com/a/b/c", "d"),
            "https://mangabahcesi.com/a/b/d"
        );
    }

    #[test]
    fn strip_domain_keeps_path_and_query() {
        assert_eq!(
            strip_domain("https://mangabahcesi.com/Tr/Manga/x/?a=1#frag"),
            "/Tr/Manga/x/?a=1#frag"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }
}
