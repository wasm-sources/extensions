use ext_common::api::SourceError;
use scraper::{ElementRef, Node, Selector};
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn normalize_text(text: &str) -> String {
    text.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw, None);
    normalize_text(&raw)
}

#[cfg(test)]
pub(crate) fn jsoup_text_without(el: ElementRef<'_>, skip: &Selector) -> String {
    let mut raw = String::new();
    append_text(el, &mut raw, Some(skip));
    normalize_text(&raw)
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            if value.starts_with("http://") || value.starts_with("https://") {
                value.to_owned()
            } else {
                base.join(value).map_or_default(Into::into)
            }
        }
        _ => base.as_str().to_owned(),
    }
}

#[cfg(test)]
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

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}')
}

fn is_block(tag: &str) -> bool {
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

fn append_text(element: ElementRef<'_>, text: &mut String, skip: Option<&Selector>) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => text.push_str(&node.text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let Some(child) = ElementRef::wrap(node) else {
                    continue;
                };
                if skip.is_some_and(|selector| selector.matches(&child)) {
                    continue;
                }
                let block = is_block(tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                append_text(child, text, skip);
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
    use scraper::Html;

    use super::*;

    fn text(html: &str) -> String {
        let doc = Html::parse_fragment(html);
        jsoup_text(doc.root_element())
    }

    #[test]
    fn collapses_whitespace_and_joins_inline_elements() {
        assert_eq!(
            text("<div>Kế Hoạch <span>Trao Đổi</span>\n  Mẹ</div>"),
            "Kế Hoạch Trao Đổi Mẹ"
        );
    }

    #[test]
    fn skips_the_hidden_long_text_toggle() {
        let doc = Html::parse_fragment(
            "<div class=\"hide-long-text\">Story <div class=\"hide-long-text-shadow\">More</div></div>",
        );
        let element = doc.root_element();
        let div = element
            .select(&parse_selector(".hide-long-text").unwrap())
            .next()
            .unwrap();
        assert_eq!(jsoup_text(div), "Story More");
        assert_eq!(
            jsoup_text_without(div, &parse_selector(".hide-long-text-shadow").unwrap()),
            "Story"
        );
    }

    #[test]
    fn a_missing_attribute_resolves_to_the_base_url_like_jsoup() {
        let doc = Html::parse_fragment("<img alt=\"x\">");
        let image = doc
            .root_element()
            .select(&parse_selector("img").unwrap())
            .next()
            .unwrap();
        let base = Url::parse("https://teletruyen.com/danh-sach?page=2").unwrap();
        assert_eq!(abs_url(&base, image, "data-src"), base.as_str());
        assert_eq!(
            abs_url(&base, image, "src"),
            "https://teletruyen.com/danh-sach?page=2"
        );
    }

    #[test]
    fn keeps_the_path_and_query_without_the_domain() {
        assert_eq!(
            strip_domain("https://teletruyen.com/ke-hoach?x=1"),
            "/ke-hoach?x=1"
        );
        assert_eq!(strip_domain("/ke-hoach"), "/ke-hoach");
    }
}
