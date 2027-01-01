use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

const DATA_TAGS: &[&str] = &["script", "style"];

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn append_normalised(out: &mut String, text: &str) {
    let mut last_was_white = false;
    let mut reached_non_white = false;
    let strip_leading = out.ends_with(char::is_whitespace);
    for ch in text.chars() {
        if ch.is_whitespace() {
            if (strip_leading && !reached_non_white) || last_was_white {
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
}

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                if !node
                    .ancestors()
                    .any(|ancestor| matches!(ancestor.value(), Node::Element(e) if DATA_TAGS.contains(&e.name())))
                {
                    append_normalised(&mut out, &text.text);
                }
            }
            Node::Element(element)
                if !out.is_empty()
                    && (BLOCK_TAGS.contains(&element.name()) || element.name() == "br")
                    && !out.ends_with(char::is_whitespace) =>
            {
                out.push(' ');
            }
            Node::Document | Node::Fragment | Node::Doctype(_) | Node::Comment(_) | Node::Element(_) | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

pub(crate) fn each_text(doc: &scraper::Html, selector: &Selector) -> Vec<String> {
    doc.select(selector).map(jsoup_text).collect()
}

#[must_use]
pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

fn attr_or_null(el: ElementRef<'_>, attr: &str) -> Option<String> {
    el.attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[must_use]
pub(crate) fn resolve(base: &str, value: &str) -> String {
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    Url::parse(base)
        .ok()
        .and_then(|url| url.join(value).ok())
        .map_or_else(String::new, Into::into)
}

#[must_use]
pub(crate) fn image_url(base: &Url, el: ElementRef<'_>, source_base: &str) -> Option<String> {
    let widest = attr_or_null(el, "data-srcset")
        .or_else(|| attr_or_null(el, "srcset"))
        .and_then(|srcset| {
            srcset
                .split(',')
                .map(|entry| entry.trim().split(' ').collect::<Vec<_>>())
                .filter(|parts| parts.len() == 2)
                .max_by_key(|parts| {
                    parts
                        .get(1)
                        .copied()
                        .unwrap_or_default()
                        .trim_end_matches('w')
                        .parse::<i64>()
                        .unwrap_or(0)
                })
                .and_then(|parts| parts.first().map(|url| resolve(source_base, url.trim())))
        });
    widest
        .or_else(|| attr_or_null(el, "data-src").map(|value| resolve(source_base, &value)))
        .or_else(|| {
            attr_or_null(el, "src").map(|value| {
                let absolute = abs_url(base, el, "src");
                if absolute.is_empty() { value } else { absolute }
            })
        })
}

pub(crate) fn base_url_of(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

pub(crate) fn first<'a>(doc: &'a scraper::Html, selector: &Selector) -> Option<ElementRef<'a>> {
    doc.select(selector).next()
}

#[must_use]
pub(crate) fn text_of(el: Option<ElementRef<'_>>) -> Option<String> {
    el.map(jsoup_text)
}
