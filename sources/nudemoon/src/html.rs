use ext_common::Response;
use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn charset_name(value: &str) -> Option<String> {
    value.split(';').find_map(|part| {
        let (name, value) = part.trim().split_once('=')?;
        if name.trim().eq_ignore_ascii_case("charset") {
            Some(
                value
                    .trim()
                    .trim_matches(|character| character == '"' || character == '\'')
                    .to_ascii_lowercase(),
            )
        } else {
            None
        }
    })
}

pub(crate) fn response_text(response: &Response) -> String {
    let charset = response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, value)| charset_name(value));
    match charset.as_deref() {
        Some("windows-1251" | "cp1251") => {
            let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&response.body);
            text.into_owned()
        }
        _ => response.text(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn response(headers: &[(&str, &str)], body: &[u8]) -> Response {
        Response {
            code: 200,
            url: "https://example.test/".to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.to_vec(),
        }
    }

    #[test]
    fn windows_1251_bodies_are_decoded() {
        let bytes = [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2];
        let response = response(
            &[("Content-Type", "text/html; charset=windows-1251")],
            &bytes,
        );
        assert_eq!(response_text(&response), "Привет");
    }

    #[test]
    fn utf8_bodies_are_left_to_the_http_client() {
        let response = response(
            &[("Content-Type", "text/html; charset=utf-8")],
            "Привет".as_bytes(),
        );
        assert_eq!(response_text(&response), "Привет");
    }

    #[test]
    fn resolve_href_keeps_absolute_paths() {
        assert_eq!(
            resolve_href("https://nude-moon.org/all_manga?views", "/8152-x.html"),
            "https://nude-moon.org/8152-x.html"
        );
        assert_eq!(
            strip_domain("https://nude-moon.org/8152-x.html"),
            "/8152-x.html"
        );
    }
}
