use std::collections::HashSet;

use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn error(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|err| error(format!("invalid selector {css}: {err}")))
}

pub(crate) fn select<'a>(
    root: ElementRef<'a>,
    css: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if !css.contains(":contains(") {
        let sel = selector(css)?;
        return Ok(std::iter::once(root)
            .filter(|el| sel.matches(el))
            .chain(root.select(&sel))
            .collect());
    }
    let mut matches = HashSet::new();
    for arm in css.split(',') {
        matches.extend(select_arm(root, arm.trim())?.into_iter().map(|el| el.id()));
    }
    Ok(std::iter::once(root)
        .chain(root.descendent_elements().filter(|el| el.id() != root.id()))
        .filter(|el| matches.contains(&el.id()))
        .collect())
}

fn select_arm<'a>(root: ElementRef<'a>, arm: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if let Some((outer, nested)) = arm.split_once(":has(> ")
        && let Some((label, tail)) = nested.split_once(")) ")
        && let Some((label_css, label_text)) = label.split_once(":contains(")
    {
        let label_css = selector(label_css)?;
        let mut matches = Vec::new();
        for candidate in select(root, outer)? {
            if candidate
                .child_elements()
                .any(|el| label_css.matches(&el) && own_text(el) == label_text)
            {
                matches.extend(select(candidate, tail)?);
            }
        }
        return Ok(matches);
    }
    let Some((head, predicate)) = arm.split_once(":contains(") else {
        return select(root, arm);
    };
    let (needle, tail) = predicate
        .split_once(')')
        .ok_or_else(|| error(format!("invalid text selector {arm}")))?;
    let needle = needle.to_lowercase();
    let mut out = Vec::new();
    for anchor in select(root, head)? {
        if text(anchor).to_lowercase().contains(&needle) {
            out.extend(select_after(anchor, tail)?);
        }
    }
    Ok(out)
}

fn select_after<'a>(
    anchor: ElementRef<'a>,
    tail: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if tail.is_empty() {
        return Ok(vec![anchor]);
    }
    if let Some(sibling_tail) = tail.trim_start().strip_prefix('+') {
        let Some(sibling) = anchor.next_siblings().find_map(ElementRef::wrap) else {
            return Ok(Vec::new());
        };
        let (head, remainder) = sibling_tail
            .trim_start()
            .split_once(' ')
            .unwrap_or_else(|| (sibling_tail.trim_start(), ""));
        if !selector(head)?.matches(&sibling) {
            return Ok(Vec::new());
        }
        return if remainder.is_empty() {
            Ok(vec![sibling])
        } else {
            select_arm(sibling, remainder)
        };
    }
    let tail = tail.trim_start();
    if tail.starts_with('>') {
        let sel = selector(&format!(":scope {tail}"))?;
        return Ok(anchor.select(&sel).collect());
    }
    Ok(select_arm(anchor, tail)?
        .into_iter()
        .filter(|el| el.id() != anchor.id())
        .collect())
}

pub(crate) fn first<'a>(
    root: ElementRef<'a>,
    css: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(select(root, css)?.into_iter().next())
}

pub(crate) fn attr<'a>(elements: &[ElementRef<'a>], key: &str) -> &'a str {
    elements
        .iter()
        .find_map(|el| el.attr(key))
        .unwrap_or_default()
}

pub(crate) fn text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw);
    normalize(&raw)
}

fn append_text(el: ElementRef<'_>, raw: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(txt) => raw.push_str(&txt.text),
            Node::Element(tag) => {
                let name = tag.name();
                if matches!(name, "script" | "style") {
                    continue;
                }
                let block = matches!(
                    name,
                    "address"
                        | "article"
                        | "aside"
                        | "blockquote"
                        | "br"
                        | "dd"
                        | "div"
                        | "dl"
                        | "dt"
                        | "fieldset"
                        | "figcaption"
                        | "figure"
                        | "footer"
                        | "form"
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
                );
                if block {
                    raw.push(' ');
                }
                if let Some(nested) = ElementRef::wrap(child) {
                    append_text(nested, raw);
                }
                if block {
                    raw.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    normalize(
        &el.children()
            .filter_map(|child| match child.value() {
                Node::Text(node) => Some(node.text.as_ref()),
                Node::Element(node) if node.name() == "br" => Some(" "),
                Node::Document
                | Node::Fragment
                | Node::Doctype(_)
                | Node::Comment(_)
                | Node::Element(_)
                | Node::ProcessingInstruction(_) => None,
            })
            .collect::<String>(),
    )
}

fn normalize(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn doc_base(doc: &Html, location: &Url) -> Result<Url, SourceError> {
    let base = first(doc.root_element(), "base[href]")?;
    Ok(base
        .and_then(|el| location.join(el.attr("href")?).ok())
        .unwrap_or_else(|| location.clone()))
}

pub(crate) fn abs(base: &Url, value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && Url::parse(trimmed).is_ok()
    {
        return trimmed.to_owned();
    }
    base.join(trimmed).map_or_default(Into::into)
}

pub(crate) fn strip_domain(value: &str) -> String {
    let candidate = value.replace(' ', "%20");
    Url::parse(&candidate).map_or_else(
        |_| value.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex_val),
                bytes.get(i + 2).copied().and_then(hex_val),
            )
        {
            decoded.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded.push(byte);
        i += 1;
    }
    String::from_utf8(decoded).unwrap_or_else(|_| input.to_owned())
}

const fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_selectors_keep_document_order_and_distinguish_own_text() {
        let doc = Html::parse_document(
            "<div><span>Artist <i>First</i></span><b>Artist</b><span>Second</span></div>",
        );
        let found = select(
            doc.root_element(),
            "b:contains(Artist)+span, span:contains(Artist)",
        )
        .unwrap();
        assert_eq!(
            found.iter().copied().map(own_text).collect::<Vec<_>>(),
            ["Artist", "Second"]
        );
        assert_eq!(text(*found.first().unwrap()), "Artist First");
    }

    #[test]
    fn strip_domain_percent_decodes_like_java_uri() {
        assert_eq!(
            strip_domain("https://arabtaku.com/manga/not-safe-for-work-%e2%99%a1/"),
            "/manga/not-safe-for-work-♡/"
        );
        assert_eq!(
            strip_domain("https://example.test/manga/a/?x=1#frag"),
            "/manga/a/?x=1#frag"
        );
    }

    #[test]
    fn abs_preserves_non_ascii_absolute_urls() {
        let base = Url::parse("https://shijiescans.com/seri/").unwrap();
        let raw = "https://shijiescans.com/wp-content/uploads/2024/01/½A.png";
        assert_eq!(abs(&base, raw), raw);
        assert_eq!(
            abs(&base, "/img/a.png"),
            "https://shijiescans.com/img/a.png"
        );
    }
}
