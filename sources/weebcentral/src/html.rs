use std::fmt::Write as _;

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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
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

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    let Ok(selector) = Selector::parse("base[href]") else {
        return Ok(parsed);
    };
    let Some(href) = doc
        .select(&selector)
        .next()
        .and_then(|base| base.attr("href").map(str::trim))
        .filter(|href| !href.is_empty())
    else {
        return Ok(parsed);
    };
    Ok(parsed.join(href).unwrap_or(parsed))
}

pub(crate) fn document_location(doc: &Html, response_url: &str) -> Result<String, SourceError> {
    Ok(doc_base_url(doc, response_url)?.to_string())
}

pub(crate) fn query_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=%".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding_matches_okhttp() {
        assert_eq!(query_encode("Best Match"), "Best%20Match");
        assert_eq!(query_encode("Latest Updates"), "Latest%20Updates");
        assert_eq!(query_encode("love"), "love");
        assert_eq!(query_encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(query_encode("100%"), "100%25");
    }

    #[test]
    fn strip_domain_keeps_path_and_query() {
        assert_eq!(
            strip_domain("https://weebcentral.com/series/1/One-Piece"),
            "/series/1/One-Piece"
        );
        assert_eq!(strip_domain("/already/relative"), "/already/relative");
    }

    #[test]
    fn jsoup_text_collapses_whitespace() {
        let doc = Html::parse_fragment("<div id=x>  a\n b   c </div>");
        let selector = Selector::parse("#x").unwrap();
        let element = doc.select(&selector).next().unwrap();
        assert_eq!(jsoup_text(element), "a b c");
    }

    #[test]
    fn location_is_the_response_url() {
        let doc = Html::parse_document(
            r#"<head><link rel="canonical" href="https://weebcentral.com/series/1/Real"></head>"#,
        );
        assert_eq!(
            document_location(&doc, "https://weebcentral.com/series/1/zzzz").unwrap(),
            "https://weebcentral.com/series/1/zzzz"
        );
    }
}
