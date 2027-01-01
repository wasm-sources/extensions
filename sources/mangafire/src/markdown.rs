use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Html, Node};
use url::Url;

static BLOCK_MARKER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t]|$)|[-+](?:[ \t]|$)|~{3}|[-=:|~][-=:|~ \t]*$)").ok()
});
static ORDERED_MARKER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t]|$)").ok());
static LIST_START: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:- |[0-9]+\. )").ok());

const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "caption",
    "center",
    "dd",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "menu",
    "nav",
    "noscript",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
];

fn escape_syntax(text: &str) -> String {
    let mut out = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index != 0 {
            out.push('\n');
        }
        for ch in line.trim_start_matches([' ', '\t']).chars() {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    if let Some(re) = BLOCK_MARKER.as_ref() {
        out = re.replace_all(&out, r"\$0").into_owned();
    }
    if let Some(re) = ORDERED_MARKER.as_ref() {
        out = re.replace_all(&out, r"$1\$2$3").into_owned();
    }
    out
}

fn escape_backticks(text: &str) -> String {
    let last = text.rfind('`');
    let mut out = String::new();
    for (i, ch) in text.char_indices() {
        if Some(i) < last && ch == '`' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn encode_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

pub(crate) fn link(label: &str, url: &str) -> String {
    format!("[{label}]({})", encode_url(url))
}

pub(crate) fn alt_titles(titles: &[String]) -> impl Iterator<Item = String> + '_ {
    let mut seen = HashSet::new();
    titles
        .iter()
        .map(|title| title.trim())
        .filter(move |title| !title.is_empty() && seen.insert(*title))
        .map(|title| escape_backticks(&escape_syntax(title)))
}

pub(crate) fn list(label: &str, lines: impl Iterator<Item = String>) -> Option<String> {
    let mut lines = lines.peekable();
    lines.peek()?;
    let mut out = format!("**{label}:**");
    for line in lines {
        let _formatted = write!(out, "\n- {line}");
    }
    Some(out)
}

pub(crate) fn rating(value: f32, count: i32) -> String {
    let value = f64::from(value);
    let halves = (value * 10.0 / 10.0 - 0.5).ceil().clamp(0.0, 10.0);
    let halves = (0..10).take_while(|n| f64::from(*n) < halves).count();
    let rounded = format!("{:.2}", (value * 100.0).round() / 100.0);
    let number = rounded.trim_end_matches('0').trim_end_matches('.');
    format!(
        "{}{}{} {number} ({count})",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

pub(crate) fn html(input: &str) -> String {
    let html = Html::parse_fragment(input);
    let mut raw = String::new();
    children(html.root_element(), false, &mut raw);
    let mut lines = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        let trimmed = line.trim_start_matches([' ', '\t']);
        let marker = LIST_START.as_ref().is_some_and(|re| re.is_match(trimmed));
        let (indent, body) = if marker {
            line.split_at(line.len() - trimmed.len())
        } else {
            ("", trimmed)
        };
        let body = body
            .split(' ')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !(body.is_empty() && lines.last().is_some_and(String::is_empty)) {
            lines.push(format!("{indent}{body}"));
        }
    }
    escape_backticks(lines.join("\n").trim())
}

fn children(parent: ElementRef<'_>, bold: bool, out: &mut String) {
    for node in parent.children() {
        if let Some(el) = ElementRef::wrap(node) {
            element(el, bold, out);
        } else if let Node::Text(text) = node.value() {
            append_text(&text.text, out);
        }
    }
}

fn is_jsoup_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\u{a0}')
}

fn append_text(text: &str, out: &mut String) {
    let collapsed = text
        .split(is_jsoup_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if text.starts_with(is_jsoup_space) {
        out.push(' ');
    }
    out.push_str(&escape_syntax(&collapsed));
    if !collapsed.is_empty() && text.ends_with(is_jsoup_space) {
        out.push(' ');
    }
}

fn element(el: ElementRef<'_>, bold: bool, out: &mut String) {
    let name = el.value().name();
    let bold_marker = if bold { "" } else { "**" };
    match name {
        "script" | "style" => {}
        "br" => out.push('\n'),
        "b" | "strong" => inline(el, true, Some(bold_marker), out),
        "i" | "em" => inline(el, bold, Some("*"), out),
        "a" => inline(el, bold, None, out),
        "ul" | "ol" => html_list(el, bold, name == "ol", out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            inline(el, true, Some(bold_marker), out);
            out.push_str("\n\n");
        }
        name if BLOCKS.contains(&name) => {
            out.push_str("\n\n");
            children(el, bold, out);
            out.push_str("\n\n");
        }
        _ => children(el, bold, out),
    }
}

fn inline(el: ElementRef<'_>, bold: bool, marker: Option<&str>, out: &mut String) {
    let mut raw = String::new();
    children(el, bold, &mut raw);
    let text = raw.trim();
    if text.is_empty() {
        out.push_str(&raw);
        return;
    }
    let start = raw.len() - raw.trim_start().len();
    out.push_str(&raw[..start]);
    if let Some(marker) = marker {
        if !text.contains('\n') && wraps_emphasis(el, text, out) {
            out.push_str(marker);
            out.push_str(text);
            out.push_str(marker);
        } else {
            out.push_str(text);
        }
    } else if let Some(url) = el
        .attr("href")
        .filter(|url| !text.contains('\n') && url.starts_with("http") && Url::parse(url).is_ok())
    {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        out.push_str(&link(text, url));
    } else {
        out.push_str(text);
    }
    out.push_str(&raw[start + text.len()..]);
}

fn wraps_emphasis(el: ElementRef<'_>, text: &str, before: &str) -> bool {
    let after = el.next_sibling().and_then(|node| match node.value() {
        Node::Text(text) => text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let punctuation = |ch: char| !ch.is_alphanumeric() && !ch.is_whitespace();
    let blocks_open = before
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
        && text.chars().next().is_some_and(punctuation);
    let blocks_close = after.is_some_and(char::is_alphanumeric)
        && text.chars().next_back().is_some_and(punctuation);
    !(blocks_open || blocks_close)
}

fn html_list(el: ElementRef<'_>, bold: bool, ordered: bool, out: &mut String) {
    out.push_str("\n\n");
    for node in el.children() {
        if let Some(child) = ElementRef::wrap(node) {
            if child.value().name() == "li" {
                continue;
            }
            element(child, bold, out);
        } else if let Node::Text(text) = node.value() {
            append_text(&text.text, out);
        }
        out.push_str("\n\n");
    }
    for (index, item) in el
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "li")
        .enumerate()
    {
        let mut raw = String::new();
        children(item, bold, &mut raw);
        if raw.trim().is_empty() {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let continuation = format!("\n{}", " ".repeat(marker.len()));
        out.push_str(&marker);
        out.push_str(
            &raw.trim()
                .lines()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(&continuation),
        );
        out.push('\n');
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_html_without_creating_unintended_markup() {
        assert_eq!(
            html("<p>---<br>- test<br><b>A <strong>B</strong></b></p><p><a href='/x'>C</a></p>"),
            "\\---\n\\- test\n**A B**\n\nC"
        );
    }
}
