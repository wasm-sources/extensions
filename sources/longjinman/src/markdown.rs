use std::fmt::Write;
use std::sync::LazyLock;

use ego_tree::NodeRef;
use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

use crate::html::{abs_url, is_block, is_html_space, normalize_text};

static BLOCK_MARKER: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:\s|$)|[-+](?:\s|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
});
static ORDERED_MARKER: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t]|$)"));
static EXTRA_NEWLINES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"\n{3,}"));
static INNER_SPACES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(\S)[ \t]{2,}"));
static LIST_MARKER: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^(?:- |[0-9]+\. )"));

fn escape_syntax(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    let mut escaped = String::new();
    for ch in indented.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    if let Ok(marker) = BLOCK_MARKER.as_ref() {
        escaped = marker.replace_all(&escaped, r"\$0").into_owned();
    }
    if let Ok(marker) = ORDERED_MARKER.as_ref() {
        escaped = marker.replace_all(&escaped, r"${1}\${2}${3}").into_owned();
    }
    escaped
}

fn escape_backticks(text: &str) -> String {
    let mut remaining = text.matches('`').count();
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '`' {
            remaining -= 1;
            if remaining > 0 {
                escaped.push('\\');
            }
        }
        escaped.push(ch);
    }
    escaped
}

pub(crate) fn description(element: Option<ElementRef<'_>>, base: &Url) -> Option<String> {
    element
        .map(|element| render(element, base))
        .filter(|text| !text.is_empty())
}

fn render(element: ElementRef<'_>, base: &Url) -> String {
    let raw = children(element, base, false);
    let lines = raw
        .split('\n')
        .map(|line| {
            let line = line.trim_end_matches([' ', '\t']);
            let trimmed = line.trim_start_matches([' ', '\t']);
            if LIST_MARKER
                .as_ref()
                .is_ok_and(|regex| regex.is_match(trimmed))
            {
                line
            } else {
                trimmed
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let lines = INNER_SPACES.as_ref().map_or_else(
        |_| lines.clone(),
        |re| re.replace_all(&lines, "$1 ").into_owned(),
    );
    let lines = EXTRA_NEWLINES.as_ref().map_or_else(
        |_| lines.clone(),
        |re| re.replace_all(&lines, "\n\n").into_owned(),
    );
    escape_backticks(lines.trim())
}

fn children(element: ElementRef<'_>, base: &Url, bold: bool) -> String {
    let mut out = String::new();
    for node in element.children() {
        append(&mut out, node, base, bold);
    }
    out
}

fn append(out: &mut String, node: NodeRef<'_, Node>, base: &Url, bold: bool) {
    if let Node::Text(text) = node.value() {
        let normalized = normalize_text(&text.text);
        if text.text.starts_with(is_html_space) {
            out.push(' ');
        }
        out.push_str(&escape_syntax(&normalized));
        if !normalized.is_empty() && text.text.ends_with(is_html_space) {
            out.push(' ');
        }
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    match element.value().name() {
        "br" => out.push('\n'),
        "img" | "script" | "style" => {}
        "b" | "strong" => append_inline(out, element, base, true, if bold { "" } else { "**" }),
        "i" | "em" => append_inline(out, element, base, bold, "*"),
        "a" => append_inline(out, element, base, bold, ""),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_inline(out, element, base, true, if bold { "" } else { "**" });
            out.push_str("\n\n");
        }
        "ul" | "ol" => append_list(out, element, base, bold),
        tag => {
            let delimiter = if is_block(tag) { "\n\n" } else { "" };
            out.push_str(delimiter);
            out.push_str(&children(element, base, bold));
            out.push_str(delimiter);
        }
    }
}

fn append_inline(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool, marker: &str) {
    let content = children(element, base, bold);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let before = out.chars().last();
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let punctuation = |ch: char| !ch.is_alphanumeric() && !ch.is_whitespace();
    let after = element.next_sibling().and_then(|node| match node.value() {
        Node::Text(text) => text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(before.is_some_and(char::is_alphanumeric) && text.starts_with(punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric) && text.ends_with(punctuation));
    let link = (element.value().name() == "a").then(|| abs_url(base, element, "href"));
    if let Some(url) = link.filter(|url| url.starts_with("http") && !text.contains('\n')) {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        let url = url
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('`', "%60");
        let _formatted = write!(out, "[{text}]({url})");
    } else if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_list(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool) {
    out.push_str("\n\n");
    for node in element
        .children()
        .filter(|node| ElementRef::wrap(*node).is_none_or(|el| el.value().name() != "li"))
    {
        append(out, node, base, bold);
        out.push_str("\n\n");
    }
    for (index, item) in element
        .child_elements()
        .filter(|el| el.value().name() == "li")
        .enumerate()
    {
        let marker = if element.value().name() == "ol" {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let content = children(item, base, bold);
        if !content.trim().is_empty() {
            out.push_str(&marker);
            out.push_str(
                &content
                    .trim()
                    .lines()
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(&format!("\n{}", " ".repeat(marker.len()))),
            );
            out.push('\n');
        }
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::{Html, Selector};

    #[test]
    fn descriptions_keep_markup_but_drop_wrapping_blocks() {
        let doc = Html::parse_fragment(
            "<div><p>A <strong>bold</strong> <a href='/x'>link</a><br>next</p></div>",
        );
        let element = doc.select(&Selector::parse("div").unwrap()).next();
        let base = Url::parse("https://long52.com").unwrap();
        assert_eq!(
            description(element, &base).as_deref(),
            Some("A **bold** [link](https://long52.com/x)\nnext")
        );
    }

    #[test]
    fn list_items_become_markdown_bullets() {
        let doc = Html::parse_fragment("<div><ul><li>One</li><li>Two</li></ul></div>");
        let element = doc.select(&Selector::parse("div").unwrap()).next();
        let base = Url::parse("https://long52.com").unwrap();
        assert_eq!(description(element, &base).as_deref(), Some("- One\n- Two"));
    }
}
