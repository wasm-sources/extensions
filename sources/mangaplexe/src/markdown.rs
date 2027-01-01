use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

use crate::html::abs_url;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_LINE_BREAKS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn escape_markdown_syntax(input: &str) -> String {
    let without_indent = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    without_indent
        .split('\n')
        .map(escape_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_line(line: &str) -> String {
    let mut escaped = String::with_capacity(line.len());
    for ch in line.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    if is_block_start(&escaped) {
        return format!("\\{escaped}");
    }
    let bytes = escaped.as_bytes();
    let digits = bytes.iter().take_while(|&&b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && escaped[digits + 1..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        return format!("{}\\{}", &escaped[..digits], &escaped[digits..]);
    }
    escaped
}

fn is_block_start(line: &str) -> bool {
    let bytes = line.as_bytes();
    match bytes.first() {
        Some(b'>') => true,
        Some(b'#') => {
            let hashes = bytes.iter().take_while(|&&b| b == b'#').count();
            (1..=6).contains(&hashes)
                && line[hashes..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        }
        Some(b'~') => line.starts_with("~~~"),
        Some(b'-' | b'=' | b':' | b'|')
            if bytes
                .iter()
                .all(|&b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t')) =>
        {
            true
        }
        Some(b'-' | b'+') => line[1..].chars().next().is_none_or(char::is_whitespace),
        _ => false,
    }
}

fn escape_backticks(input: &str) -> String {
    input
        .split('\n')
        .map(|line| {
            let Some(last) = line.rfind('`') else {
                return line.to_owned();
            };
            let mut out = String::with_capacity(line.len());
            for (index, ch) in line.char_indices() {
                if ch == '`' && index < last {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_text_node(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_whitespace = false;
    for ch in raw.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            pending_whitespace = true;
            continue;
        }
        if pending_whitespace {
            out.push(' ');
            pending_whitespace = false;
        }
        out.push(ch);
    }
    if pending_whitespace {
        out.push(' ');
    }
    out
}

const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        if self.last_is_rating {
            if let Some(last) = self.sections.last_mut() {
                last.push('\n');
                last.push_str(&text);
            }
        } else if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(formatted);
    }

    pub(crate) fn description_html(&mut self, element: ElementRef<'_>, base: Option<&Url>) {
        self.add(Some(element_to_markdown(element, base)));
    }

    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::with_capacity(self.sections.len());
        for section in self.sections {
            if section != SEPARATOR || (kept.last().is_some_and(|last| last != SEPARATOR)) {
                kept.push(section);
            }
        }
        if kept.last().is_some_and(|last| last == SEPARATOR) {
            kept.pop();
        }
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "div"
            | "blockquote"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "caption"
            | "tr"
            | "td"
            | "th"
            | "article"
            | "main"
            | "center"
    )
}

pub(crate) fn element_to_markdown(element: ElementRef<'_>, base: Option<&Url>) -> String {
    let mut raw = String::new();
    append_children(element, false, base, &mut raw);
    let cleaned = clean_lines(&raw);
    escape_backticks(cleaned.trim())
}

fn clean_lines(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&clean_line(line));
    }
    out
}

fn clean_line(line: &str) -> String {
    let no_end = line.trim_end_matches([' ', '\t']);
    let trimmed_start = no_end.trim_start_matches([' ', '\t']);
    let keep_indent = trimmed_start.starts_with("- ") || starts_with_ordered_marker(trimmed_start);
    let stage = if keep_indent { no_end } else { trimmed_start };
    collapse_inner_spaces(stage)
}

fn starts_with_ordered_marker(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

fn collapse_inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut seen_non_whitespace = false;
    let mut pending = 0usize;
    for ch in line.chars() {
        if matches!(ch, ' ' | '\t') {
            if seen_non_whitespace {
                pending += 1;
            } else {
                out.push(ch);
            }
        } else {
            if pending > 0 {
                out.push(' ');
                pending = 0;
            }
            seen_non_whitespace = true;
            out.push(ch);
        }
    }
    out
}

fn append_children(parent: ElementRef<'_>, bold: bool, base: Option<&Url>, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(text) => {
                let normalized = normalize_text_node(text.text.as_ref());
                append_text(&normalized, out);
            }
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(node) {
                    append_element(element, bold, base, out);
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

fn append_element(element: ElementRef<'_>, bold: bool, base: Option<&Url>, out: &mut String) {
    match element.value().name() {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(element, if bold { "" } else { "**" }, true, base, out),
        "i" | "em" => append_emphasis(element, "*", bold, base, out),
        "a" => append_link(element, bold, base, out),
        "ul" => append_list(element, false, bold, base, out),
        "ol" => append_list(element, true, bold, base, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(element, if bold { "" } else { "**" }, true, base, out);
            out.push_str("\n\n");
        }
        tag if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_children(element, bold, base, out);
            out.push_str("\n\n");
        }
        _ => append_children(element, bold, base, out),
    }
}

fn append_text(text: &str, out: &mut String) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn split_edges(content: &str) -> (String, String) {
    let leading: String = content
        .chars()
        .take_while(|ch| ch.is_whitespace())
        .collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|ch| ch.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    (leading, trailing)
}

fn append_emphasis(
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: Option<&Url>,
    out: &mut String,
) {
    let mut content = String::new();
    append_children(element, bold, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let (leading, trailing) = split_edges(&content);
    out.push_str(&leading);
    let after = element
        .next_sibling()
        .and_then(|sibling| match sibling.value() {
            Node::Text(text) => normalize_text_node(text.text.as_ref()).chars().next(),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        });
    let first_is_punctuation = text.chars().next().is_some_and(is_punctuation);
    let last_is_punctuation = text.chars().last().is_some_and(is_punctuation);
    let opens = !(out.chars().last().is_some_and(char::is_alphanumeric) && first_is_punctuation);
    let closes = !(after.is_some_and(char::is_alphanumeric) && last_is_punctuation);
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&trailing);
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn append_link(element: ElementRef<'_>, bold: bool, base: Option<&Url>, out: &mut String) {
    let mut content = String::new();
    append_children(element, bold, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let (leading, trailing) = split_edges(&content);
    out.push_str(&leading);
    let url = abs_url(base, element, "href");
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&url));
        out.push(')');
    }
    out.push_str(&trailing);
}

fn append_list(
    element: ElementRef<'_>,
    ordered: bool,
    bold: bool,
    base: Option<&Url>,
    out: &mut String,
) {
    out.push_str("\n\n");
    for child in element.children() {
        let is_item = matches!(child.value(), Node::Element(item) if item.name() == "li");
        if is_item {
            continue;
        }
        match child.value() {
            Node::Text(text) => {
                let normalized = normalize_text_node(text.text.as_ref());
                append_text(&normalized, out);
            }
            Node::Element(_) => {
                if let Some(child_element) = ElementRef::wrap(child) {
                    append_element(child_element, bold, base, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
        out.push_str("\n\n");
    }
    let mut index = 0usize;
    for child in element.children() {
        if let Some(item) = ElementRef::wrap(child)
            && item.value().name() == "li"
        {
            let marker = if ordered {
                format!("{}. ", index + 1)
            } else {
                "- ".to_owned()
            };
            index += 1;
            let mut item_text = String::new();
            append_children(item, bold, base, &mut item_text);
            let trimmed = item_text.trim();
            if !trimmed.is_empty() {
                let replacement = format!("\n{}", " ".repeat(marker.len()));
                let indented = MARKDOWN_LINE_BREAKS.as_ref().map_or_else(
                    || trimmed.to_owned(),
                    |re| re.replace_all(trimmed, replacement.as_str()).into_owned(),
                );
                out.push_str(&marker);
                out.push_str(&indented);
                out.push('\n');
            }
        }
    }
    out.push('\n');
}
