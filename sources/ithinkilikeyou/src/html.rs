use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn doc_base_url(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_whitespace = false;
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            if last_was_whitespace {
                continue;
            }
            out.push(' ');
            last_was_whitespace = true;
        } else {
            out.push(character);
            last_was_whitespace = false;
        }
    }
    out
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    normalise_whitespace(&raw)
        .trim_matches(|character: char| character <= ' ')
        .to_owned()
}

pub(crate) fn unescape_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let sentinel = '\u{E000}';
    let escaped = text.replace('<', &sentinel.to_string());
    let fragment = Html::parse_fragment(&escaped);
    let decoded: String = fragment.root_element().text().collect();
    decoded.replace(sentinel, "<")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_entities_without_touching_tags() {
        assert_eq!(
            unescape_entities("A &amp; B &#8211; <em>C</em>"),
            "A & B \u{2013} <em>C</em>"
        );
        assert_eq!(unescape_entities("plain"), "plain");
    }

    #[test]
    fn text_collapses_ascii_whitespace_only() {
        let doc = Html::parse_fragment("<p> a\u{3000}  b </p>");
        let element = doc.select(&parse_selector("p").unwrap()).next().unwrap();
        assert_eq!(jsoup_text(element), "a\u{3000} b");
    }

    #[test]
    fn resolves_relative_urls() {
        let base = Url::parse("https://ithinkilikeyou.net/series/one/").unwrap();
        let doc = Html::parse_document(r#"<a href="../two/">two</a>"#);
        let link = doc.select(&parse_selector("a").unwrap()).next().unwrap();
        assert_eq!(
            abs_url(&base, link, "href"),
            "https://ithinkilikeyou.net/series/two/"
        );
    }
}
