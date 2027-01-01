use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "audio",
    "blockquote",
    "body",
    "canvas",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "ins",
    "isindex",
    "li",
    "link",
    "listing",
    "main",
    "marquee",
    "math",
    "menu",
    "meta",
    "nav",
    "noframes",
    "noscript",
    "ol",
    "p",
    "plaintext",
    "pre",
    "script",
    "search",
    "section",
    "style",
    "summary",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
    "video",
    "xmp",
];

const DATA_TAGS: &[&str] = &["script", "style"];

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_block(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

fn is_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{0C}' | '\u{A0}')
}

fn append_normalised(out: &mut String, text: &str) {
    let mut last_was_space = false;
    let mut reached_non_space = false;
    let strip_leading = out.ends_with(is_space);
    for ch in text.chars() {
        if is_space(ch) {
            if (strip_leading && !reached_non_space) || last_was_space {
                continue;
            }
            out.push(' ');
            last_was_space = true;
        } else {
            out.push(ch);
            last_was_space = false;
            reached_non_space = true;
        }
    }
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                if !node.ancestors().any(|ancestor| {
                    matches!(ancestor.value(), Node::Element(element) if DATA_TAGS.contains(&element.name()))
                }) {
                    append_normalised(&mut out, &text.text);
                }
            }
            Node::Element(element)
                if !out.is_empty()
                    && (is_block(element.name()) || element.name() == "br")
                    && !out.ends_with(is_space) =>
            {
                out.push(' ');
            }
            Node::Document | Node::Fragment | Node::Doctype(_) | Node::Comment(_) | Node::Element(_) | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim_matches(is_space).to_owned()
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    match base.join(value) {
        Ok(url) => url.into(),
        Err(_) => String::new(),
    }
}

pub(crate) fn strip_domain(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    match rest.find('/') {
        Some(index) => rest[index..].to_owned(),
        None => "/".to_owned(),
    }
}

pub(crate) fn base_url_of(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

pub(crate) fn first_containing<'a>(
    doc: &'a scraper::Html,
    css: &str,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let selector = parse_selector(css)?;
    let needle = needle.to_lowercase();
    Ok(doc
        .select(&selector)
        .find(|element| jsoup_text(*element).to_lowercase().contains(&needle)))
}

pub(crate) fn first_with_child_containing<'a>(
    doc: &'a scraper::Html,
    parent_css: &str,
    child_css: &str,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let parents = parse_selector(parent_css)?;
    let children = parse_selector(child_css)?;
    let needle = needle.to_lowercase();
    Ok(doc.select(&parents).find(|element| {
        element
            .select(&children)
            .any(|child| jsoup_text(child).to_lowercase().contains(&needle))
    }))
}

pub(crate) fn cred_value(doc: &scraper::Html, needle: &str) -> Result<Option<String>, SourceError> {
    let Some(parent) = first_with_child_containing(doc, ".mp-cred", ".mp-cred-k", needle)? else {
        return Ok(None);
    };
    let value_selector = parse_selector(".mp-cred-v")?;
    Ok(parent.select(&value_selector).next().map(jsoup_text))
}

pub(crate) fn substring_after_containing(
    doc: &scraper::Html,
    css: &str,
    needle: &str,
    after: &str,
) -> Result<Option<String>, SourceError> {
    let Some(element) = first_containing(doc, css, needle)? else {
        return Ok(None);
    };
    let text = jsoup_text(element);
    Ok(text
        .split_once(after)
        .map(|(_, rest)| rest.trim().to_owned()))
}
