use std::collections::HashSet;

use ext_common::api::SourceError;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    normalize_ws(&raw)
}

#[must_use]
pub(crate) fn elements_text<'a>(elements: impl IntoIterator<Item = ElementRef<'a>>) -> String {
    elements
        .into_iter()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[must_use]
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
    normalize_ws(&raw)
}

#[must_use]
pub(crate) fn text_excluding_direct_children(el: ElementRef<'_>, skip_tags: &[&str]) -> String {
    let mut raw = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(text.text.as_ref()),
            Node::Element(element) => {
                if !skip_tags.contains(&element.name())
                    && let Some(child_el) = ElementRef::wrap(child)
                {
                    for piece in child_el.text() {
                        raw.push_str(piece);
                    }
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    normalize_ws(&raw)
}

fn normalize_ws(raw: &str) -> String {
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

#[must_use]
pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[must_use]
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

pub(crate) fn select_jsoup<'a>(
    root: ElementRef<'a>,
    selector: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let mut matched = HashSet::new();
    for part in split_selector_list(selector) {
        for el in select_single_part(root, part)? {
            matched.insert(el.id());
        }
    }
    if matched.is_empty() {
        return Ok(Vec::new());
    }
    let mut ordered = Vec::with_capacity(matched.len());
    for node in root.descendants() {
        if matched.contains(&node.id())
            && let Some(el) = ElementRef::wrap(node)
        {
            ordered.push(el);
        }
    }
    Ok(ordered)
}

fn select_single_part<'a>(
    root: ElementRef<'a>,
    part: &str,
) -> Result<Vec<ElementRef<'a>>, SourceError> {
    if let Some((before, inner, after)) = split_pseudo(part, ":contains(") {
        let base_css = format!("{before}{after}");
        let sel = parse_selector(base_css.trim())?;
        let needle = inner.to_lowercase();
        let out = select_self_and_descendants(root, &sel)
            .into_iter()
            .filter(|el| jsoup_text(*el).to_lowercase().contains(&needle))
            .collect();
        return Ok(out);
    }
    if let Some((before, inner, after)) = split_pseudo(part, ":has(") {
        let outer_sel = parse_selector(before.trim())?;
        let inner_sel = parse_selector(inner.trim())?;
        let outers: Vec<_> = select_self_and_descendants(root, &outer_sel)
            .into_iter()
            .filter(|el| el.select(&inner_sel).next().is_some())
            .collect();
        let tail = after.trim();
        if tail.is_empty() {
            return Ok(outers);
        }
        let tail_sel = parse_selector(tail)?;
        let mut results = Vec::new();
        for outer in outers {
            results.extend(outer.select(&tail_sel));
        }
        return Ok(results);
    }
    let sel = parse_selector(part)?;
    Ok(select_self_and_descendants(root, &sel))
}

fn select_self_and_descendants<'a>(root: ElementRef<'a>, sel: &Selector) -> Vec<ElementRef<'a>> {
    let mut out = Vec::new();
    if sel.matches(&root) {
        out.push(root);
    }
    out.extend(root.select(sel));
    out
}

fn split_selector_list(selector: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in selector.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let piece = selector[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = selector[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn split_pseudo<'a>(selector: &'a str, marker: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let pos = selector.find(marker)?;
    let before = &selector[..pos];
    let rest = &selector[pos + marker.len()..];
    let mut depth = 1usize;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((before, &rest[..idx], &rest[idx + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_jsoup_handles_contains_and_has() {
        let doc = Html::parse_document(
            r#"
            <div class="row">
                <ul>
                    <li>Other names: Alt 1, Alt 2</li>
                    <li><i class="fa-tags"></i><a class="btn-danger">Action</a></li>
                </ul>
            </div>
            <div class="row">
                <h3>Summary</h3>
                <p>Hello world</p>
            </div>
            <div class="pagination">
                <a class="disabled">»</a>
                <a>»</a>
            </div>
            "#,
        );
        let root = doc.root_element();
        let alt = select_jsoup(root, "li:contains(Other names)").unwrap();
        assert_eq!(alt.len(), 1);
        assert_eq!(own_text(*alt.first().unwrap()), "Other names: Alt 1, Alt 2");

        let genres = select_jsoup(root, "li:has(.fa-tags) a.btn-danger").unwrap();
        assert_eq!(genres.len(), 1);
        assert_eq!(jsoup_text(*genres.first().unwrap()), "Action");

        let desc = select_jsoup(
            root,
            "div.detail .content, div.row ~ div.row:has(h3:first-child) p, .summary-content p",
        )
        .unwrap();
        assert_eq!(elements_text(desc), "Hello world");

        let next = select_jsoup(
            root,
            "div.col-lg-9 button.btn-info, .pagination a:contains(»):not(.disabled)",
        )
        .unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(jsoup_text(*next.first().unwrap()), "»");
    }

    #[test]
    fn select_jsoup_matches_self_like_jsoup() {
        let doc =
            Html::parse_document(r#"<div class="list-chapters"><a href="/c/1">Ch 1</a></div>"#);
        let a_sel = parse_selector(".list-chapters > a").unwrap();
        let a = doc.select(&a_sel).next().unwrap();
        let matched = select_jsoup(a, "a").unwrap();
        assert_eq!(matched.len(), 1);
        assert_eq!(matched.first().unwrap().attr("href"), Some("/c/1"));
    }
}
