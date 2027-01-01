use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn text_of(el: Option<ElementRef<'_>>) -> String {
    el.map_or_else(String::new, text)
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(t.text.as_ref()),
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

pub(crate) fn doc_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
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

pub(crate) fn closest<'a>(el: ElementRef<'a>, css: &Selector) -> Option<ElementRef<'a>> {
    if matches(el, css) {
        return Some(el);
    }
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .find(|ancestor| matches(*ancestor, css))
}

fn matches(el: ElementRef<'_>, css: &Selector) -> bool {
    el.parent()
        .and_then(ElementRef::wrap)
        .is_some_and(|parent| parent.select(css).next() == Some(el))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(strip_domain("https://akaya.io/serie/645"), "/serie/645");
        assert_eq!(
            strip_domain("https://akaya.io/serie/645?tab=1#top"),
            "/serie/645?tab=1#top"
        );
        assert_eq!(strip_domain("/relative"), "/relative");
    }

    #[test]
    fn abs_url_resolves_against_the_base() {
        let base = Url::parse("https://akaya.io/serie/645").expect("base");
        let doc = Html::parse_document(r#"<img src="/img/a.png" alt="x">"#);
        let img = doc
            .select(&selector("img").expect("selector"))
            .next()
            .expect("img");
        assert_eq!(abs_url(&base, img, "src"), "https://akaya.io/img/a.png");
        assert_eq!(abs_url(&base, img, "data-src"), "");
    }

    #[test]
    fn text_collapses_whitespace() {
        let doc = Html::parse_document("<div>\n  a  <span>b</span>\tc </div>");
        let div = doc
            .select(&selector("div").expect("selector"))
            .next()
            .expect("div");
        assert_eq!(text(div), "a b c");
        assert_eq!(own_text(div), "a c");
    }
}
