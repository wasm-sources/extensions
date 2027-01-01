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

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(v) if !v.is_empty() => resolve(base, v),
        _ => String::new(),
    }
}

fn resolve(base: &Url, rel: &str) -> String {
    if Url::parse(rel).is_ok() {
        return rel.to_owned();
    }
    let origin = base.origin().ascii_serialization();
    if let Some(rest) = rel.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    if rel.starts_with('/') {
        return format!("{origin}{rel}");
    }
    let path = base.path();
    let dir = path.rfind('/').map_or("/", |index| &path[..=index]);
    format!("{origin}{dir}{rel}")
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(q) = parsed.query() {
                out.push('?');
                out.push_str(q);
            }
            if let Some(f) = parsed.fragment() {
                out.push('#');
                out.push_str(f);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(html: &str, css: &str) -> (Html, String) {
        let doc = Html::parse_document(html);
        let sel = parse_selector(css).unwrap();
        let text = doc.select(&sel).next().map_or_default(jsoup_text);
        (doc, text)
    }

    #[test]
    fn jsoup_text_collapses_whitespace_and_joins_blocks() {
        let (_, text) = element("<div><h2>\n  A   b </h2></div>", "div");
        assert_eq!(text, "A b");
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://example.org/a/b/?x=1#c"),
            "/a/b/?x=1#c"
        );
        assert_eq!(strip_domain("/a/b/"), "/a/b/");
    }

    #[test]
    fn abs_url_resolves_against_the_response_url() {
        let doc = Html::parse_document(r#"<img src="/cover.jpg">"#);
        let base = Url::parse("https://example.org/posts/1/").unwrap();
        let sel = parse_selector("img").unwrap();
        let url = abs_url(&base, doc.select(&sel).next().unwrap(), "src");
        assert_eq!(url, "https://example.org/cover.jpg");
    }

    #[test]
    fn doc_base_url_honours_a_base_element() {
        let doc = Html::parse_document(r#"<base href="https://cdn.example.org/x/">"#);
        let base = doc_base_url(&doc, "https://example.org/posts/1/").unwrap();
        assert_eq!(base.as_str(), "https://cdn.example.org/x/");
    }
}
