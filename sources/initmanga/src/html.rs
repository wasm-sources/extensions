use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

use crate::crypto::decode_base64;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn text_or_null(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.is_empty()).then_some(text)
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

pub(crate) fn attr_or_null(el: ElementRef<'_>, attr: &str) -> Option<String> {
    el.attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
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

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> Option<String> {
    ["data-original-src", "data-src", "src"]
        .into_iter()
        .map(|attr| abs_url(base, el, attr))
        .find(|url| !url.is_empty() && !url.starts_with("data:"))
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

pub(crate) fn encoded_path(raw_url: &str) -> Result<String, SourceError> {
    let parsed = Url::parse(raw_url)
        .map_err(|error| SourceError::Other(format!("invalid url {raw_url}: {error}")))?;
    Ok(parsed.path().to_owned())
}

pub(crate) fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let link_sel = parse_selector("ul.uk-pagination li:not(.uk-disabled) a")?;
    let next_sel = parse_selector("[uk-pagination-next]")?;
    Ok(doc
        .select(&link_sel)
        .any(|anchor| anchor.select(&next_sel).next().is_some()))
}

pub(crate) fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let sel = parse_selector("div.manga-info-details")?;
    let Some(container) = doc.select(&sel).next() else {
        return Ok(None);
    };
    let needle = format!("{label}:");
    for child in container.children() {
        if let Node::Text(text) = child.value()
            && text.text.trim() == needle
        {
            for sibling in child.next_siblings() {
                if let Some(elem) = ElementRef::wrap(sibling) {
                    return Ok(text_or_null(elem));
                }
            }
            return Ok(None);
        }
    }
    Ok(None)
}

pub(crate) fn script_contents(doc: &Html) -> Result<Vec<String>, SourceError> {
    let sel = parse_selector("script")?;
    let mut out = Vec::new();
    for script in doc.select(&sel) {
        if let Some(src) = script.attr("src")
            && let Some((_, encoded)) = src.split_once("base64,")
            && !encoded.is_empty()
            && let Ok(bytes) = decode_base64(encoded)
            && let Ok(decoded) = String::from_utf8(bytes)
        {
            out.push(decoded);
            continue;
        }
        out.push(script.text().collect());
    }
    Ok(out)
}

pub(crate) fn object_literal(script: &str) -> Option<&str> {
    let start = script.find('{')?;
    let end = script.rfind('}')?;
    (start <= end).then(|| &script[start..=end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_value_finds_next_element_after_label_text_node() {
        let html = Html::parse_document(
            r#"<div class="manga-info-details">Yazar: <span>Jane Doe</span><br>İllüstratör: <a href="/a">John</a></div>"#,
        );
        assert_eq!(
            info_value(&html, "Yazar").unwrap().as_deref(),
            Some("Jane Doe")
        );
        assert_eq!(
            info_value(&html, "İllüstratör").unwrap().as_deref(),
            Some("John")
        );
        assert_eq!(info_value(&html, "Other").unwrap(), None);
    }

    #[test]
    fn has_next_page_detects_enabled_next_link_only() {
        let enabled = Html::parse_document(
            r#"<ul class="uk-pagination"><li><a href="/p/2"><span uk-pagination-next></span></a></li></ul>"#,
        );
        assert!(has_next_page(&enabled).unwrap());

        let disabled = Html::parse_document(
            r##"<ul class="uk-pagination"><li class="uk-disabled"><a href="#"><span uk-pagination-next></span></a></li></ul>"##,
        );
        assert!(!has_next_page(&disabled).unwrap());
    }

    #[test]
    fn script_contents_decodes_base64_data_uri() {
        let html = Html::parse_document(
            r#"<script src="data:text/javascript;base64,dmFyIHggPSB7ImEiOjF9Ow=="></script><script>var y = 2;</script>"#,
        );
        let scripts = script_contents(&html).unwrap();
        assert_eq!(scripts, vec!["var x = {\"a\":1};", "var y = 2;"]);
        assert_eq!(object_literal(scripts.first().unwrap()), Some("{\"a\":1}"));
    }
}
