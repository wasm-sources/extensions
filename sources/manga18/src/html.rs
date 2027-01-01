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

pub(crate) fn elements_text<'a>(elements: impl IntoIterator<Item = ElementRef<'a>>) -> String {
    elements
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Html {
        Html::parse_document(html)
    }

    fn first<'a>(html: &'a Html, css: &str) -> Result<ElementRef<'a>, Box<dyn std::error::Error>> {
        let selector = Selector::parse(css).map_err(|error| format!("{error}"))?;
        html.select(&selector)
            .next()
            .ok_or_else(|| format!("no element matches {css}").into())
    }

    #[test]
    fn text_is_whitespace_normalized_like_jsoup() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<div class=\"x\">\n  Secret <b>Class</b>\n  Uncensored </div>");
        assert_eq!(jsoup_text(first(&html, ".x")?), "Secret Class Uncensored");
        Ok(())
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://18porncomic.com/comic/a/?x=1#frag"),
            "/comic/a/?x=1#frag"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }

    #[test]
    fn abs_url_resolves_against_the_base() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<a href=\"/comic/x\">x</a>");
        let base = Url::parse("https://18porncomic.com/list-manga/1")?;
        assert_eq!(
            abs_url(&base, first(&html, "a")?, "href"),
            "https://18porncomic.com/comic/x"
        );
        Ok(())
    }
}
