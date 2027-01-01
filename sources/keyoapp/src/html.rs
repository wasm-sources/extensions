use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static IMG_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"url\(['"]?([^()'"\[]+)"#).ok());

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

pub(crate) fn attr_or_null(el: ElementRef<'_>, key: &str) -> Option<String> {
    el.attr(key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn text_or_null(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.is_empty()).then_some(text)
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

pub(crate) fn select_first_including_self<'a>(
    el: ElementRef<'a>,
    selector: &Selector,
) -> Option<ElementRef<'a>> {
    if selector.matches(&el) {
        Some(el)
    } else {
        el.select(selector).next()
    }
}

pub(crate) fn next_element_sibling(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    el.next_siblings().find_map(ElementRef::wrap)
}

pub(crate) fn following_element_siblings(
    el: ElementRef<'_>,
) -> impl Iterator<Item = ElementRef<'_>> {
    el.next_siblings().filter_map(ElementRef::wrap)
}

pub(crate) fn is_novel(el: ElementRef<'_>) -> bool {
    if is_novel_node(el) {
        return true;
    }
    el.descendants()
        .filter_map(ElementRef::wrap)
        .any(is_novel_node)
}

fn is_novel_node(el: ElementRef<'_>) -> bool {
    if el
        .attr("data-type")
        .is_some_and(|v| v.eq_ignore_ascii_case("novel"))
    {
        return true;
    }
    if el
        .attr("aria-label")
        .is_some_and(|v| v.eq_ignore_ascii_case("novel"))
    {
        return true;
    }
    el.value().name() == "span" && own_text(el).eq_ignore_ascii_case("novel")
}

pub(crate) fn parse_status(el: Option<ElementRef<'_>>) -> i32 {
    let Some(el) = el else {
        return 0;
    };
    let text = jsoup_text(el);
    let first = text.split(' ').next().unwrap_or("").to_lowercase();
    match first.as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "dropped" => 5,
        "paused" | "hiatus" => 6,
        _ => 0,
    }
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-lazy-src").is_some() {
        abs_url(base, el, "data-lazy-src")
    } else if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else {
        abs_url(base, el, "src")
    }
}

pub(crate) fn background_image_url(el: ElementRef<'_>, selector: &Selector) -> Option<String> {
    let target = select_first_including_self(el, selector)?;
    let style = target.attr("style")?;
    let raw = IMG_RE.as_ref()?.captures(style)?.get(1)?.as_str();
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "w")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut qp = url.query_pairs_mut();
        qp.clear();
        for (k, v) in pairs {
            qp.append_pair(&k, &v);
        }
        qp.append_pair("w", "480");
    }
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_resizes_background_image_url() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"<div style="background-image: url('https://i0.wp.com/cdn.meowing.org/uploads/abc?w=200&q=80')"></div>"#,
        );
        let sel = parse_selector("*[style*=background-image]")?;
        let root = html.root_element();
        assert_eq!(
            background_image_url(root, &sel).as_deref(),
            Some("https://i0.wp.com/cdn.meowing.org/uploads/abc?q=80&w=480")
        );
        Ok(())
    }

    #[test]
    fn detects_novels_on_self_and_descendants() {
        let d1 = Html::parse_document(r#"<div class="x" data-type="Novel"></div>"#);
        let d2 = Html::parse_document(r#"<div class="x"><span>novel</span></div>"#);
        let d3 =
            Html::parse_document(r#"<div class="x" data-type="Manhwa"><span>Manhwa</span></div>"#);
        let sel = Selector::parse(".x").unwrap();
        assert!(is_novel(d1.select(&sel).next().unwrap()));
        assert!(is_novel(d2.select(&sel).next().unwrap()));
        assert!(!is_novel(d3.select(&sel).next().unwrap()));
    }
}
