use std::fmt::Write as _;

use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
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

pub(crate) fn extract_image_url(base: &Url, el: ElementRef<'_>) -> String {
    let src = abs_url(base, el, "src");
    if src.is_empty() {
        return abs_url(base, el, "data-src");
    }
    src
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
    let Ok(base_sel) = Selector::parse("base[href]") else {
        return Ok(parsed);
    };
    let Some(href) = doc
        .select(&base_sel)
        .next()
        .and_then(|base| base.attr("href").map(str::trim))
        .filter(|href| !href.is_empty())
    else {
        return Ok(parsed);
    };
    Ok(parsed.join(href).unwrap_or(parsed))
}

pub(crate) fn parse_fragment(html: &str) -> Html {
    Html::parse_fragment(html)
}

pub(crate) fn form_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte == b' ' {
            out.push('+');
        } else if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=%+".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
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
    fn form_encoding_uses_plus_for_spaces() {
        assert_eq!(form_encode("a b"), "a+b");
        assert_eq!(form_encode("a&b"), "a%26b");
        assert_eq!(form_encode("love"), "love");
    }

    #[test]
    fn query_encoding_uses_percent_twenty() {
        assert_eq!(query_encode("a b"), "a%20b");
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://truyentvn.net/some-manga.html"),
            "/some-manga.html"
        );
    }

    #[test]
    fn fragment_urls_resolve_against_the_base() {
        let html = parse_fragment("<a href=\"/x.html\" title=\"X\">x</a>");
        let link = html.select(&selector("a").unwrap()).next().unwrap();
        assert_eq!(
            abs_url(
                &Url::parse("https://truyentvn.net/a/").unwrap(),
                link,
                "href"
            ),
            "https://truyentvn.net/x.html"
        );
    }
}
