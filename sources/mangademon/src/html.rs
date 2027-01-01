use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_space = false;
    for ch in raw.chars() {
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
    out.trim_matches(' ').to_owned()
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    normalize(&raw)
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

pub(crate) fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(base) = doc.select(&selector).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el.attr(attr).map(str::trim) else {
        return String::new();
    };
    if value.is_empty() {
        return String::new();
    }
    if value.to_lowercase().starts_with("http://") || value.to_lowercase().starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_default(Into::into)
}

pub(crate) fn stored_url(href: &str) -> String {
    href.replace(' ', "+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_whitespace_normalized() {
        let doc = Html::parse_document("<div id='a'>  a\n b  </div>");
        let selector = parse_selector("#a").unwrap();
        let element = doc.select(&selector).next().unwrap();
        assert_eq!(jsoup_text(element), "a b");
    }

    #[test]
    fn own_text_skips_child_elements() {
        let doc = Html::parse_document("<h1 id='a'>Title<br><div>40287040</div></h1>");
        let selector = parse_selector("#a").unwrap();
        let element = doc.select(&selector).next().unwrap();
        assert_eq!(own_text(element), "Title");
    }

    #[test]
    fn stored_url_keeps_escapes_and_replaces_spaces() {
        assert_eq!(
            stored_url("/manga/Barbarian%2527s-Adventure"),
            "/manga/Barbarian%2527s-Adventure"
        );
        assert_eq!(stored_url("/manga/A B"), "/manga/A+B");
    }
}
