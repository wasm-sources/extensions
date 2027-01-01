use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_jsoup_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let mut out = String::with_capacity(raw.len());
    let mut last_was_white = false;
    let mut reached_non_white = false;
    for ch in raw.chars() {
        if is_jsoup_whitespace(ch) {
            if !reached_non_white || last_was_white {
                continue;
            }
            out.push(' ');
            last_was_white = true;
        } else {
            out.push(ch);
            last_was_white = false;
            reached_non_white = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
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

pub(crate) fn next_element_sibling(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    el.next_siblings().find_map(ElementRef::wrap)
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
        let html = doc("<div class=\"x\">\n  Stop <b>Smoking</b>\n  Now\u{3000}Here </div>");
        assert_eq!(
            jsoup_text(first(&html, ".x")?),
            "Stop Smoking Now\u{3000}Here"
        );
        Ok(())
    }

    #[test]
    fn abs_url_resolves_against_the_base() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<img src=\"/wp-content/uploads/cover.png\">");
        let base = Url::parse("https://hentai-origines.com/manga/stop-smoking/")?;
        assert_eq!(
            abs_url(&base, first(&html, "img")?, "src"),
            "https://hentai-origines.com/wp-content/uploads/cover.png"
        );
        Ok(())
    }

    #[test]
    fn next_element_sibling_skips_text_nodes() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<dl><dt>Auteur</dt>\n  <dd>AA</dd></dl>");
        let dt = first(&html, "dt")?;
        let dd = next_element_sibling(dt).ok_or("missing dd")?;
        assert_eq!(jsoup_text(dd), "AA");
        Ok(())
    }
}
