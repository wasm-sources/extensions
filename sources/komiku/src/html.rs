use ext_common::api::SourceError;
use percent_encoding::percent_decode_str;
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

pub(crate) fn contains_any<W: AsRef<str>>(haystack: &str, words: &[W]) -> bool {
    let lower = haystack.to_lowercase();
    words
        .iter()
        .any(|word| lower.contains(&word.as_ref().to_lowercase()))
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

fn split_at_query(url: &str) -> (&str, &str) {
    match url.find(['?', '#']) {
        Some(index) => url.split_at(index),
        None => (url, ""),
    }
}

fn decode_path(url: &str) -> String {
    let (path, rest) = split_at_query(url);
    format!("{}{rest}", percent_decode_str(path).decode_utf8_lossy())
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => decode_path(&resolve_url(base, value)),
        _ => String::new(),
    }
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.contains("://") {
        return value.to_owned();
    }
    let origin = format!("{}://{}", base.scheme(), base.authority());
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    if value.starts_with('/') {
        return format!("{origin}{value}");
    }
    if value.starts_with('?') || value.starts_with('#') {
        return format!("{origin}{}{value}", base.path());
    }
    let path = base.path();
    let directory = path.rfind('/').map_or("/", |index| &path[..=index]);
    format!("{origin}{directory}{value}")
}

pub(crate) fn remove_query(raw_url: &str) -> String {
    let Some(query_start) = raw_url.find('?') else {
        return raw_url.to_owned();
    };
    let tail = &raw_url[query_start..];
    match tail.find('#') {
        Some(fragment_start) => {
            format!("{}{}", &raw_url[..query_start], &tail[fragment_start..])
        }
        None => raw_url[..query_start].to_owned(),
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    let decoded = decode_path(raw_url);
    let Some((_, rest)) = decoded.split_once("://") else {
        return decoded;
    };
    match rest.find(['/', '?', '#']) {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_query_drops_the_query_and_keeps_the_rest() {
        assert_eq!(
            remove_query("https://thumbnail.komiku.org/a/b.jpg?resize=450,235&quality=60"),
            "https://thumbnail.komiku.org/a/b.jpg"
        );
        assert_eq!(
            remove_query("https://thumbnail.komiku.org/a/b.jpg?w=500#top"),
            "https://thumbnail.komiku.org/a/b.jpg#top"
        );
        assert_eq!(
            remove_query("https://komiku.org/a/b/"),
            "https://komiku.org/a/b/"
        );
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://komiku.org/manga/one-piece/#top"),
            "/manga/one-piece/#top"
        );
        assert_eq!(strip_domain("/plain/path"), "/plain/path");
    }

    #[test]
    fn strip_domain_percent_decodes_the_path() {
        assert_eq!(
            strip_domain("https://komiku.org/manga/37-5%e2%84%83-hidden-love/"),
            "/manga/37-5\u{2103}-hidden-love/"
        );
        assert_eq!(
            strip_domain("https://komiku.org/manga/one-piece/?q=%e2%84%83"),
            "/manga/one-piece/?q=%e2%84%83"
        );
    }

    #[test]
    fn resolve_url_follows_the_original_string_joining() {
        let base = Url::parse("https://komiku.org/manga/one-piece/").unwrap();
        let cases = [
            (
                "https://komiku.org/manga/other/",
                "https://komiku.org/manga/other/",
            ),
            (
                "/one-piece-chapter-1/",
                "https://komiku.org/one-piece-chapter-1/",
            ),
            (
                "cover.jpg?w=500",
                "https://komiku.org/manga/one-piece/cover.jpg?w=500",
            ),
            ("//img.komiku.org/a.webp", "https://img.komiku.org/a.webp"),
            ("?page=2", "https://komiku.org/manga/one-piece/?page=2"),
        ];
        for (value, expected) in cases {
            assert_eq!(resolve_url(&base, value), expected);
        }
    }

    #[test]
    fn contains_any_ignores_case() {
        assert!(contains_any("td Judul ALTERNATIF:", &["judul alternatif"]));
        assert!(!contains_any("Author:", &["status"]));
    }
}
