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

pub(crate) fn parse(body: &str) -> Html {
    Html::parse_document(body)
}

pub(crate) fn parse_body_fragment(body: &str) -> Html {
    Html::parse_fragment(body)
}

pub(crate) fn base_url(html: &Html, response_url: &str) -> Result<Url, SourceError> {
    let href = selector("base[href]")
        .ok()
        .and_then(|sel| html.select(&sel).next())
        .and_then(|el| el.attr("href").map(str::to_owned));
    if let Some(href) = href
        && let Ok(base) = Url::parse(response_url)
        && let Ok(resolved) = base.join(href.trim())
    {
        return Ok(resolved);
    }
    Url::parse(response_url).map_err(|error| SourceError::Other(error.to_string()))
}

pub(crate) fn abs_attr(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el.attr(attr) else {
        return String::new();
    };
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

pub(crate) fn without_domain(base_url: &str, url: &str) -> String {
    url.strip_prefix(base_url)
        .map_or_else(|| url.to_owned(), str::to_owned)
}

pub(crate) fn extract_image_url(base: &Url, img: ElementRef<'_>) -> Option<String> {
    let raw_url = abs_attr(base, img, "src");
    if raw_url.is_empty() {
        return None;
    }
    let image_param = Url::parse(&raw_url).ok().and_then(|url| {
        url.query_pairs()
            .find(|(name, _)| name == "url")
            .map(|(_, value)| value.into_owned())
    });
    let Some(image_param) = image_param else {
        return Some(raw_url);
    };
    if image_param.starts_with("http") {
        Some(image_param)
    } else if image_param.starts_with('/') {
        Some(format!(
            "{}{image_param}",
            base.as_str().trim_end_matches('/')
        ))
    } else {
        Some(format!(
            "{}/{image_param}",
            base.as_str().trim_end_matches('/')
        ))
    }
}

pub(crate) fn has_descendant(el: ElementRef<'_>, css: &str) -> bool {
    selector(css).is_ok_and(|sel| el.select(&sel).next().is_some())
}

pub(crate) fn first_ancestor<'a>(
    el: ElementRef<'a>,
    predicate: impl Fn(ElementRef<'a>) -> bool,
) -> Option<ElementRef<'a>> {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .find(|ancestor| predicate(*ancestor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_the_next_image_proxy_url() {
        let base = Url::parse("https://truyen18.co/").unwrap();
        let html = parse(
            r#"<img src="/_next/image?url=https%3A%2F%2Fcdn.truyen18.co%2F%2Fcover.webp&amp;w=3840&amp;q=75">"#,
        );
        let sel = selector("img").unwrap();
        let url = extract_image_url(&base, html.select(&sel).next().unwrap());
        assert_eq!(url.as_deref(), Some("https://cdn.truyen18.co//cover.webp"));
    }

    #[test]
    fn keeps_plain_image_urls() {
        let base = Url::parse("https://truyen18.co/").unwrap();
        let html = parse(r#"<img src="https://cdn/x.jpg">"#);
        let sel = selector("img").unwrap();
        let url = extract_image_url(&base, html.select(&sel).next().unwrap());
        assert_eq!(url.as_deref(), Some("https://cdn/x.jpg"));
    }

    #[test]
    fn finds_the_nearest_matching_ancestor() {
        let doc = parse(
            r#"<div class="card"><a href="/x"><img src="/i.jpg"></a><a href="/x"><h3>t</h3></a></div>"#,
        );
        let link = selector("a[href^=\"/doc\"]").unwrap();
        assert!(doc.select(&link).next().is_none());
        let heading = selector("h3").unwrap();
        let ancestor = first_ancestor(doc.select(&heading).next().unwrap(), |el| {
            el.value()
                .has_class("card", scraper::CaseSensitivity::CaseSensitive)
        });
        assert!(ancestor.is_some());
    }
}
