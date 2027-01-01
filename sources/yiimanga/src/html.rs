use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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
        let html = doc("<div class=\"x\">\n  Taming <b>My</b>\n  Stepsister </div>");
        assert_eq!(jsoup_text(first(&html, ".x")?), "Taming My Stepsister");
        Ok(())
    }

    #[test]
    fn own_text_skips_child_elements() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<span class=\"pages\">Posted: <span>2 days ago</span></span>");
        assert_eq!(own_text(first(&html, ".pages")?), "Posted:");
        Ok(())
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://manhwaddict.com/manga/a/#b?c=1"),
            "/manga/a/#b?c=1"
        );
        assert_eq!(
            strip_domain("https://manhwaddict.com/manga/a/?x=1#frag"),
            "/manga/a/?x=1#frag"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }

    #[test]
    fn abs_url_resolves_against_the_base() -> Result<(), Box<dyn std::error::Error>> {
        let html = doc("<a href=\"/manga/x/\">x</a>");
        let base = Url::parse("https://manhwaddict.com/page/1/")?;
        assert_eq!(
            abs_url(&base, first(&html, "a")?, "href"),
            "https://manhwaddict.com/manga/x/"
        );
        Ok(())
    }
}
