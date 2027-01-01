use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    normalize_ascii_whitespace(&raw)
}

pub(crate) fn normalize_ascii_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_space = false;
    for ch in input.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    out.trim_ascii().to_owned()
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
        Some(v) if !v.is_empty() => base.join(v).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn attr_or_null(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    el.attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| base.join(value).map_or_default(Into::into))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Html {
        Html::parse_document(
            "<html><body><div id='a'>  に ほ ん  </div><div id='b'>a\u{3000}b</div></body></html>",
        )
    }

    #[test]
    fn text_is_whitespace_normalized() {
        let doc = doc();
        let sel = parse_selector("#a").unwrap();
        let el = doc.select(&sel).next().unwrap();
        assert_eq!(jsoup_text(el), "に ほ ん");
    }

    #[test]
    fn full_width_spaces_are_kept() {
        let doc = doc();
        let sel = parse_selector("#b").unwrap();
        let el = doc.select(&sel).next().unwrap();
        assert_eq!(jsoup_text(el), "a\u{3000}b");
    }
}
