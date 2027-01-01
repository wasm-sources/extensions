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
    "figcaption",
    "figure",
    "footer",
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

#[must_use]
pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    let mut last_was_white = false;
    let mut reached_non_white = false;
    for node in el.descendants() {
        match node.value() {
            Node::Text(text) => {
                if node
                    .ancestors()
                    .any(|ancestor| matches!(ancestor.value(), Node::Element(e) if DATA_TAGS.contains(&e.name())))
                {
                    continue;
                }
                let strip_leading = out.ends_with(char::is_whitespace);
                for ch in text.text.chars() {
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
            Node::Element(element)
                if !out.is_empty()
                    && (BLOCK_TAGS.contains(&element.name()) || element.name() == "br")
                    && !out.ends_with(char::is_whitespace) =>
            {
                out.push(' ');
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim().to_owned()
}

#[must_use]
pub(crate) fn whole_text(el: ElementRef<'_>) -> String {
    el.descendants()
        .filter_map(|node| match node.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect()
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
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

pub(crate) fn base_url_of(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    #[test]
    fn whole_text_keeps_the_text_nodes_verbatim() {
        let doc = Html::parse_document(
            "<p> a <b>b</b>
 c </p>",
        );
        let selector = Selector::parse("p").expect("selector");
        let paragraph = doc.select(&selector).next().expect("paragraph");
        assert_eq!(
            whole_text(paragraph).trim(),
            "a b
 c"
        );
    }

    #[test]
    fn own_text_skips_child_elements() {
        let doc = Html::parse_document("<p>作者：\n <a>X</a></p>");
        let selector = Selector::parse("p").expect("selector");
        let paragraph = doc.select(&selector).next().expect("paragraph");
        assert_eq!(own_text(paragraph), "作者：");
        assert_eq!(jsoup_text(paragraph), "作者： X");
    }

    #[test]
    fn urls_resolve_against_the_response_url() {
        let base = Url::parse("https://newxtoon5.com/comics/8067").expect("url");
        let doc = Html::parse_document(r#"<a href="/comics/8067/chapters/1062999">x</a>"#);
        let selector = Selector::parse("a").expect("selector");
        let link = doc.select(&selector).next().expect("link");
        let resolved = abs_url(&base, link, "href");
        assert_eq!(
            resolved,
            "https://newxtoon5.com/comics/8067/chapters/1062999"
        );
        assert_eq!(
            Url::parse(&resolved).expect("absolute").path(),
            "/comics/8067/chapters/1062999"
        );
    }
}
