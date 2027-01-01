use ext_common::api::SourceError;
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn find<'a>(
    scope: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(scope.select(&selector(css)?).next())
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .value()
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, String::from)
}

pub(crate) fn raw_attr<'a>(element: ElementRef<'a>, attr: &str) -> &'a str {
    element.value().attr(attr).unwrap_or_default()
}

pub(crate) fn without_domain(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let decode = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
    let mut out = decode(parsed.path());
    if let Some(query) = parsed.query() {
        out.push('?');
        out.push_str(&decode(query));
    }
    if let Some(fragment) = parsed.fragment() {
        out.push('#');
        out.push_str(&decode(fragment));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_are_stripped_and_query_kept() {
        assert_eq!(
            without_domain("https://m.mh160mh.com/kanmanhua/12094/?page=2#top"),
            "/kanmanhua/12094/?page=2#top"
        );
        assert_eq!(without_domain(""), "");
    }

    #[test]
    fn relative_links_resolve_against_the_page() {
        let base = Url::parse("https://m.mh160mh.com/kanmanhua/zaixian_hit.html").expect("url");
        let doc = scraper::Html::parse_fragment(r#"<a href="/kanmanhua/1/">x</a>"#);
        let link = find(doc.root_element(), "a")
            .expect("selector")
            .expect("link");
        assert_eq!(
            abs_url(&base, link, "href"),
            "https://m.mh160mh.com/kanmanhua/1/"
        );
        assert_eq!(abs_url(&base, link, "src"), "");
    }
}
