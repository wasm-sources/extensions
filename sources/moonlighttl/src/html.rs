use ext_common::api::{Page, SourceError};
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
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

#[must_use]
pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[must_use]
pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    for attr in ["data-lazy-src", "data-src", "data-cfsrc"] {
        if el.attr(attr).is_some() {
            return abs_url(base, el, attr);
        }
    }
    abs_url(base, el, "src")
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PostForm {
    pub action: String,
    pub fields: Vec<(String, String)>,
}

pub(crate) fn extract_post_form(doc: &Html) -> Result<Option<PostForm>, SourceError> {
    let form_sel = parse_selector("form[method=post]")?;
    let Some(form) = doc.select(&form_sel).next() else {
        return Ok(None);
    };
    let action = form.attr("action").unwrap_or_default().to_owned();
    let input_sel = parse_selector("input")?;
    let fields = form
        .select(&input_sel)
        .map(|input| {
            (
                input.attr("name").unwrap_or_default().to_owned(),
                input.attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect();
    Ok(Some(PostForm { action, fields }))
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    block_img_pages: bool,
) -> Result<Vec<Page>, SourceError> {
    let css = if block_img_pages {
        "main > div > img.block"
    } else {
        "main.contenedor.read img, main > img"
    };
    let sel = parse_selector(css)?;
    Ok(doc
        .select(&sel)
        .enumerate()
        .map(|(index, element)| {
            let image_url = if block_img_pages {
                abs_url(base, element, "src")
            } else {
                img_attr(base, element)
            };
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_post_form_fields_in_order() -> Result<(), SourceError> {
        let doc = Html::parse_document(
            r#"<form action="https://example.org/post" method="post">
                <input name="a" value="1">
                <input name="b" value="hello world">
            </form>"#,
        );
        let form = extract_post_form(&doc)?;
        assert_eq!(
            form,
            Some(PostForm {
                action: "https://example.org/post".to_owned(),
                fields: vec![
                    ("a".to_owned(), "1".to_owned()),
                    ("b".to_owned(), "hello world".to_owned()),
                ],
            })
        );
        Ok(())
    }

    #[test]
    fn parses_default_and_block_img_pages() -> Result<(), SourceError> {
        let base = Url::parse("https://example.org/ver/a/ch-1")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let default_doc = Html::parse_document(
            r#"<main class="contenedor read">
                <img data-lazy-src="/lazy.jpg" src="/fallback.jpg">
                <img data-src="/data.jpg">
                <img src="/plain.jpg">
            </main>"#,
        );
        let pages = parse_pages(&default_doc, &base, false)?;
        let urls: Vec<_> = pages
            .iter()
            .filter_map(|p| p.image_url.as_deref())
            .collect();
        assert_eq!(
            urls,
            vec![
                "https://example.org/lazy.jpg",
                "https://example.org/data.jpg",
                "https://example.org/plain.jpg",
            ]
        );

        let block_doc = Html::parse_document(
            r#"<main><div><img class="block" src="/b1.webp"><img src="/skip.webp"></div></main>"#,
        );
        let block_pages = parse_pages(&block_doc, &base, true)?;
        assert_eq!(block_pages.len(), 1);
        assert_eq!(
            block_pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://example.org/b1.webp")
        );
        Ok(())
    }
}
