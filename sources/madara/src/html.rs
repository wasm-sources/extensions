use std::collections::HashMap;

use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

pub(crate) struct Document {
    html: Html,
    selectors: HashMap<String, Selector>,
    pub(crate) location: Url,
    pub(crate) base: Url,
}

impl Document {
    pub(crate) fn new(input: &str, location: Url, selectors: &[&str]) -> Self {
        let mut html = Html::parse_document(input);
        let base = Selector::parse("base[href]")
            .ok()
            .and_then(|css| html.select(&css).next())
            .and_then(|el| el.attr("href"))
            .and_then(|href| location.join(href).ok())
            .unwrap_or_else(|| location.clone());
        let mut compiled = HashMap::new();
        let mut next_marker = 0;
        for css in selectors {
            if !compiled.contains_key(*css)
                && let Some(selector) = compile(&mut html, css, &mut next_marker)
            {
                compiled.insert((*css).to_owned(), selector);
            }
        }
        Self {
            html,
            selectors: compiled,
            location,
            base,
        }
    }

    fn selector(&self, css: &str) -> Option<Selector> {
        self.selectors
            .get(css)
            .cloned()
            .or_else(|| Selector::parse(css).ok())
    }

    pub(crate) fn all(&self, css: &str) -> Vec<ElementRef<'_>> {
        self.selector(css)
            .map_or_else(Vec::new, |selector| self.html.select(&selector).collect())
    }

    pub(crate) fn first(&self, css: &str) -> Option<ElementRef<'_>> {
        self.selector(css)
            .and_then(|selector| self.html.select(&selector).next())
    }

    pub(crate) fn inside<'a>(&self, el: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
        let relative;
        let css = if css.starts_with('>') {
            relative = format!(":scope {css}");
            &relative
        } else {
            css
        };
        let selector = self.selector(css)?;
        if selector.matches(&el) {
            Some(el)
        } else {
            el.select(&selector).next()
        }
    }

    pub(crate) fn inside_link<'a>(&self, el: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
        let relative;
        let css = if css.starts_with('>') {
            relative = format!(":scope {css}");
            &relative
        } else {
            css
        };
        let selector = self.selector(css)?;
        std::iter::once(el)
            .filter(|el| selector.matches(el))
            .chain(el.select(&selector))
            .find(|link| {
                link.attr("href")
                    .is_some_and(|value| !value.trim().is_empty())
            })
    }

    pub(crate) fn url(&self, el: ElementRef<'_>, attr: &str) -> Option<Url> {
        let href = el.attr(attr)?.trim();
        if href.is_empty() {
            return None;
        }
        self.base.join(href).ok()
    }
}

fn compile(html: &mut Html, original: &str, next_marker: &mut usize) -> Option<Selector> {
    if let Ok(selector) = Selector::parse(original) {
        return Some(selector);
    }
    let mut css = original.to_owned();
    while let Some((start, kind, arg, end)) = text_pseudo(&css) {
        let name = format!("data-madara-css-{next_marker}");
        *next_marker += 1;
        let pattern = if kind.starts_with("matches") {
            Some(Regex::new(arg).ok()?)
        } else {
            None
        };
        let needle = arg.to_lowercase();
        let subject = css[..start]
            .rsplit(|ch: char| ch.is_whitespace() || matches!(ch, ',' | '(' | '>' | '+' | '~'))
            .next()
            .filter(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-#".contains(&byte))
            })
            .and_then(|part| Selector::parse(part).ok());
        let ids: Vec<_> = html
            .tree
            .nodes()
            .filter_map(ElementRef::wrap)
            .filter(|el| subject.as_ref().is_none_or(|selector| selector.matches(el)))
            .filter(|el| {
                let value = if kind.ends_with("Own") {
                    own_text(*el)
                } else if kind == "containsData" {
                    el.text().collect()
                } else {
                    text(*el)
                };
                pattern.as_ref().map_or_else(
                    || value.to_lowercase().contains(&needle),
                    |regex| regex.is_match(&value),
                )
            })
            .map(|el| el.id())
            .collect();
        let template = Html::parse_fragment(&format!("<i {name}></i>"));
        let attr = template
            .select(&Selector::parse("i").ok()?)
            .next()?
            .value()
            .attrs
            .first()?
            .clone();
        for id in ids {
            if let Some(mut node) = html.tree.get_mut(id)
                && let Node::Element(el) = node.value()
            {
                el.attrs.push(attr.clone());
            }
        }
        css.replace_range(start..=end, &format!("[{name}]"));
    }
    Selector::parse(&css).ok()
}

fn text_pseudo(css: &str) -> Option<(usize, &str, &str, usize)> {
    let (start, spelling) = [
        "contains",
        "containsOwn",
        "containsData",
        "matches",
        "matchesOwn",
    ]
    .into_iter()
    .filter_map(|kind| css.find(&format!(":{kind}(")).map(|i| (i, kind)))
    .min_by_key(|&(i, _)| i)?;
    let begin = start + spelling.len() + 2;
    let mut depth = 1;
    let mut escaped = false;
    for (i, ch) in css[begin..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((start, spelling, &css[begin..begin + i], begin + i));
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn block(tag: &str) -> bool {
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
            | "figcaption"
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
    )
}

fn append_text(el: ElementRef<'_>, recursive: bool, output: &mut String) {
    for node in el.children() {
        match node.value() {
            Node::Text(text) => output.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => output.push(' '),
            Node::Element(element)
                if recursive && !matches!(element.name(), "script" | "style") =>
            {
                let separated = block(element.name());
                if separated {
                    output.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, true, output);
                }
                if separated {
                    output.push(' ');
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

fn is_jsoup_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}')
}

fn normalized(el: ElementRef<'_>, recursive: bool) -> String {
    let mut raw = String::new();
    append_text(el, recursive, &mut raw);
    raw.split(is_jsoup_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn text(el: ElementRef<'_>) -> String {
    normalized(el, true)
}
pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    normalized(el, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_text_inside_has_and_preserves_own_text() {
        let url = Url::parse("https://example.com/archive").unwrap();
        let selector = "dt:has(b:matchesOwn(^Title$)) + dd";
        let doc = Document::new(
            "<dl><dt><b>Title</b></dt><dd>One <em>Two</em><br> Three</dd></dl>",
            url,
            &[selector],
        );
        let dd = doc.first(selector).unwrap();
        assert_eq!(text(dd), "One Two Three");
        assert_eq!(own_text(dd), "One Three");
    }
}
