use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn required<'a>(
    root: ElementRef<'a>,
    css: &Selector,
) -> Result<ElementRef<'a>, SourceError> {
    root.select(css)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing element: {css:?}")))
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "dt"
            | "dd"
            | "fieldset"
            | "figure"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "tr"
            | "ul"
    )
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    normalize_text(&raw)
}

fn append_text(element: ElementRef<'_>, raw: &mut String) {
    if element.value().name() == "br" {
        raw.push(' ');
    }
    for node in element.children() {
        match node.value() {
            Node::Text(text) => raw.push_str(text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                if is_block(tag.name()) {
                    raw.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, raw);
                }
                if is_block(tag.name()) {
                    raw.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|node| match node.value() {
            Node::Text(text) => Some(text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize_text(&raw)
}

fn normalize_text(raw: &str) -> String {
    raw.split(|c: char| c.is_ascii_whitespace() || c == '\u{a0}')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn doc_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let base = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid document URL: {error}")))?;
    let base_href = selector("base[href]")?;
    Ok(doc
        .select(&base_href)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| base.join(href).ok())
        .unwrap_or(base))
}

pub(crate) fn resolve(base: &Url, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if Url::parse(raw).is_ok() {
        return raw.to_owned();
    }
    if !raw.contains(' ') {
        return base.join(raw).map_or_default(Into::into);
    }
    let mut marker = String::from("-foolslide-space-");
    while raw.contains(&marker) || base.as_str().contains(&marker) {
        marker.push('-');
    }
    base.join(&raw.replace(' ', &marker))
        .map_or_else(|_| String::new(), |url| url.as_str().replace(&marker, " "))
}

pub(crate) fn resolve_encoded(base: &Url, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Ok(url) = Url::parse(raw) {
        return url.into();
    }
    base.join(raw).map_or_default(Into::into)
}

pub(crate) fn strip_domain(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return raw.to_owned();
    }
    let mut result = url.path().to_owned();
    if let Some(query) = url.query() {
        result.push('?');
        result.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        result.push('#');
        result.push_str(fragment);
    }
    result
}
