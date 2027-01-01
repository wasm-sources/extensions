use ext_common::api::SourceError;
use scraper::{Element, ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw);
    normalize_text(&raw)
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
    normalize_text(&raw)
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

pub(crate) fn strip_domain(raw: &str) -> String {
    Url::parse("https://themanga.site").map_or_else(
        |_| raw.to_owned(),
        |base| {
            base.host_str()
                .and_then(|host| raw.split_once(host).map(|(_, rest)| rest.to_owned()))
                .unwrap_or_else(|| raw.to_owned())
        },
    )
}

pub(crate) fn meta(doc: &Html, label: &str) -> Option<String> {
    let labels = Selector::parse(".meta-item-label").ok()?;
    for element in doc.select(&labels) {
        if own_text(element) != label {
            continue;
        }
        let Some(sibling) = element.next_sibling_element() else {
            continue;
        };
        if !sibling
            .value()
            .classes()
            .any(|class| class == "meta-item-value")
        {
            continue;
        }
        return Some(jsoup_text(sibling));
    }
    None
}

pub(crate) fn is_html_space(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{1c}'..='\u{1f}' | '\u{a0}'
    )
}

pub(crate) fn normalize_text(text: &str) -> String {
    text.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "caption"
            | "dd"
            | "details"
            | "dialog"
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
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tfoot"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => {
                text.extend(
                    node.text
                        .chars()
                        .filter(|ch| !matches!(ch, '\u{200b}' | '\u{ad}' | '\u{feff}')),
                );
            }
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_normalizes_like_jsoup() {
        assert_eq!(normalize_text("  a \t\n b  "), "a b");
        assert_eq!(normalize_text("a\u{a0}b"), "a b");
        assert_eq!(normalize_text("a\u{3000}b"), "a\u{3000}b");
        let doc = Html::parse_document("<div><p>first</p><p>second<br>third</p></div>");
        assert_eq!(jsoup_text(doc.root_element()), "first second third");
    }

    #[test]
    fn own_text_skips_child_elements() {
        let doc = Html::parse_document(
            r#"<div class="meta-item-label">Posted: <span>2 days</span></div>"#,
        );
        let label = doc
            .select(&Selector::parse(".meta-item-label").unwrap())
            .next()
            .unwrap();
        assert_eq!(own_text(label), "Posted:");
        assert_eq!(jsoup_text(label), "Posted: 2 days");
    }

    #[test]
    fn meta_reads_the_matching_label_sibling() {
        let doc = Html::parse_document(
            r#"<div><div class="meta-item-label">Author</div><div class="meta-item-value"> A, B </div></div>
               <div><div class="meta-item-label">Artist</div><div class="meta-item-value">C</div></div>"#,
        );
        assert_eq!(meta(&doc, "Author").as_deref(), Some("A, B"));
        assert_eq!(meta(&doc, "Artist").as_deref(), Some("C"));
        assert_eq!(meta(&doc, "Type"), None);
    }

    #[test]
    fn domains_are_stripped_from_absolute_urls() {
        assert_eq!(
            strip_domain("https://themanga.site/manga/martial-peak"),
            "/manga/martial-peak"
        );
        assert_eq!(strip_domain("/manga/x"), "/manga/x");
    }
}
