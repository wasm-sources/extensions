use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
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

pub fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub fn encoded_path(raw_url: &str) -> Option<String> {
    Url::parse(raw_url).ok().map(|url| url.path().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abs_url_resolves_against_the_response_url() {
        let base = Url::parse("https://hentaithai.net/page-2").unwrap();
        let doc = Html::parse_document(r#"<a href="/t53744">x</a><a href="t1">y</a>"#);
        let sel = parse_selector("a").unwrap();
        let links: Vec<_> = doc.select(&sel).collect();
        assert_eq!(
            abs_url(&base, links[0], "href"),
            "https://hentaithai.net/t53744"
        );
        assert_eq!(
            abs_url(&base, links[1], "href"),
            "https://hentaithai.net/t1"
        );
    }

    #[test]
    fn encoded_path_keeps_the_path_only() {
        assert_eq!(
            encoded_path("https://hentaithai.net/t53744?x=1#top").as_deref(),
            Some("/t53744")
        );
        assert_eq!(encoded_path("not a url"), None);
    }

    #[test]
    fn doc_base_url_honours_base_href() {
        let doc = Html::parse_document(r#"<base href="https://cdn.example/"><a href="x">y</a>"#);
        let base = doc_base_url(&doc, "https://hentaithai.net/t1").unwrap();
        assert_eq!(base.as_str(), "https://cdn.example/");
    }
}
