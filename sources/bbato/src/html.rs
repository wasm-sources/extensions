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

pub(crate) fn image_url(base: &Url, el: ElementRef<'_>) -> Option<String> {
    let data_src = abs_attr(base, el, "data-src");
    let url = if data_src.is_empty() {
        abs_attr(base, el, "src")
    } else {
        data_src
    };
    if url.is_empty() { None } else { Some(url) }
}

pub(crate) fn without_domain(base_url: &str, url: &str) -> String {
    url.strip_prefix(base_url)
        .map_or_else(|| url.to_owned(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://bato1.co.uk/updated").unwrap()
    }

    #[test]
    fn resolves_images_and_falls_back_from_data_src() {
        let html = parse(
            r#"<div><img data-src="https://cdn/x.webp" src="/default.webp">
            <img src="/only.webp"></div>"#,
        );
        let sel = selector("img").unwrap();
        let images: Vec<Option<String>> =
            html.select(&sel).map(|el| image_url(&base(), el)).collect();
        assert_eq!(
            images,
            vec![
                Some("https://cdn/x.webp".to_owned()),
                Some("https://bato1.co.uk/only.webp".to_owned())
            ]
        );
    }

    #[test]
    fn strips_the_base_url_from_absolute_links() {
        assert_eq!(
            without_domain("https://bato1.co.uk", "https://bato1.co.uk/manga/x"),
            "/manga/x"
        );
        assert_eq!(
            without_domain("https://bato1.co.uk", "/manga/x"),
            "/manga/x"
        );
    }

    #[test]
    fn collapses_whitespace_like_jsoup() {
        let html = parse("<span class='t'>  a\n\t b  </span>");
        let sel = selector(".t").unwrap();
        let text = jsoup_text(html.select(&sel).next().unwrap());
        assert_eq!(text, "a b");
    }
}
