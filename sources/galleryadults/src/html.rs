use std::sync::LazyLock;

use ext_common::api::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static SHORTEN_TITLE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\[[^]]*]|[({][^)}]*[)}])").ok());

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn elements_text<'a>(els: impl Iterator<Item = ElementRef<'a>>) -> String {
    els.map(jsoup_text)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(t.text.as_ref()),
            Node::Element(e) if e.name() == "br" => Some(" "),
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
        Some(v) if !v.is_empty() => base.join(v).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-cfsrc").is_some() {
        abs_url(base, el, "data-cfsrc")
    } else if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else if el.attr("data-lazy-src").is_some() {
        abs_url(base, el, "data-lazy-src")
    } else if let Some(srcset) = el.attr("srcset") {
        let first = srcset.trim().split(' ').next().unwrap_or("");
        if first.is_empty() {
            String::new()
        } else {
            base.join(first).map_or_default(Into::into)
        }
    } else {
        abs_url(base, el, "src")
    }
}

pub(crate) fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(q) = parsed.query() {
                out.push('?');
                out.push_str(q);
            }
            if let Some(f) = parsed.fragment() {
                out.push('#');
                out.push_str(f);
            }
            out
        },
    )
}

pub(crate) fn shorten_title(title: &str) -> String {
    SHORTEN_TITLE_RE
        .as_ref()
        .map_or_else(
            || title.to_owned(),
            |re| re.replace_all(title, "").into_owned(),
        )
        .trim()
        .to_owned()
}

pub(crate) fn thumbnail_to_full(url: &str) -> String {
    let ext = url.rsplit('.').next().unwrap_or("");
    url.replace(&format!("t.{ext}"), &format!(".{ext}"))
}

pub(crate) fn unescape_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    Html::parse_fragment(input).root_element().text().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_double_encoded_titles() {
        assert_eq!(unescape_html_entities("Don&#039;t &amp; Go"), "Don't & Go");
        assert_eq!(unescape_html_entities("Plain"), "Plain");
    }

    #[test]
    fn shortens_bracketed_titles() {
        assert_eq!(
            shorten_title("[Author] Main Title (English) {Decensored}"),
            "Main Title"
        );
    }

    #[test]
    fn converts_thumbnail_to_full_url() {
        assert_eq!(
            thumbnail_to_full("https://i.example.com/1/2/3t.jpg"),
            "https://i.example.com/1/2/3.jpg"
        );
    }
}
