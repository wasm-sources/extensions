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

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base_element) = doc.select(&selector).next()
        && let Some(href) = base_element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

#[must_use]
pub(crate) fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://www.animexnovel.com/manhua/slug/capitulo-1/?a=1#b"),
            "/manhua/slug/capitulo-1/?a=1#b"
        );
        assert_eq!(strip_domain("/relative/"), "/relative/");
    }

    #[test]
    fn abs_url_resolves_against_the_document_base() {
        let base = Url::parse("https://www.animexnovel.com/wp-admin/admin-ajax.php").unwrap();
        let doc = Html::parse_fragment("<img src=\" /wp-content/a.webp \">");
        let selector = parse_selector("img").unwrap();
        let element = doc.select(&selector).next().unwrap();
        assert_eq!(
            abs_url(&base, element, "src"),
            "https://www.animexnovel.com/wp-content/a.webp"
        );
        assert_eq!(abs_url(&base, element, "data-missing"), "");
    }

    #[test]
    fn doc_base_url_prefers_a_base_href() {
        let doc = Html::parse_document(
            "<html><head><base href=\"https://mirror.example\"></head></html>",
        );
        let base = doc_base_url(&doc, "https://www.animexnovel.com/pesquisar").unwrap();
        assert_eq!(base.as_str(), "https://mirror.example/");
    }

    #[test]
    fn http_url_accepts_only_web_schemes() {
        assert!(http_url("https://www.animexnovel.com/manhua/slug/").is_some());
        assert!(http_url("ftp://example.com").is_none());
        assert!(http_url("love").is_none());
    }
}
