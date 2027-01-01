use std::collections::HashSet;

use scraper::{ElementRef, Html, Node};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];

#[must_use]
pub(crate) fn build_description(
    release_year: Option<i32>,
    description_html: Option<&str>,
    alt_titles: Option<&str>,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(year) = release_year {
        sections.push(format!("**Released:** {year}"));
    }
    if let Some(html) = description_html {
        let fragment = Html::parse_fragment(html);
        let md = to_markdown(fragment.root_element());
        if !md.trim().is_empty() {
            sections.push(md);
        }
    }
    if let Some(alt) = alt_titles
        && let Some(section) = format_alt_titles(&[alt])
    {
        sections.push(section);
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn format_alt_titles(titles: &[&str]) -> Option<String> {
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for raw in titles {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !seen.insert(trimmed) {
            continue;
        }
        let escaped = escape_markdown(trimmed);
        if !escaped.trim().is_empty() {
            lines.push(format!("- {escaped}"));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!("**Alternative Names:**\n{}", lines.join("\n")))
}

#[must_use]
pub(crate) fn escape_markdown(text: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(text))
}

fn escape_markdown_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let stripped = line.trim_start_matches([' ', '\t']);
        let escaped_inline = escape_inline(stripped);
        out.push_str(&escape_block_prefix(&escaped_inline));
    }
    out
}

fn escape_inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_block_prefix(line: &str) -> String {
    if line.starts_with('>') || line.starts_with("~~~") {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if let Some(rest) = line.strip_prefix('-').or_else(|| line.strip_prefix('+'))
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return format!("\\{line}");
    }
    if !line.is_empty()
        && line.starts_with(['-', '=', ':', '|', '~'])
        && line
            .bytes()
            .all(|b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = &line[digits..];
        if let Some(rest) = after.strip_prefix('.').or_else(|| after.strip_prefix(')'))
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return format!("{}\\{}", &line[..digits], after);
        }
    }
    line.to_owned()
}

fn escape_markdown_backticks(text: &str) -> String {
    let total = text.bytes().filter(|&b| b == b'`').count();
    if total < 2 {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + total);
    let mut seen = 0;
    for ch in text.chars() {
        if ch == '`' {
            seen += 1;
            if seen < total {
                out.push('\\');
            }
        }
        out.push(ch);
    }
    out
}

#[must_use]
pub(crate) fn to_markdown(el: ElementRef<'_>) -> String {
    let mut buf = String::new();
    append_children(&mut buf, el, false);
    let normalized = clean_markdown(&buf);
    escape_markdown_backticks(normalized.trim())
}

fn clean_markdown(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.split('\n') {
        let trimmed_end = line.trim_end_matches([' ', '\t']);
        let trimmed_start = strip_non_list_indent(trimmed_end);
        lines.push(collapse_inner_spaces(trimmed_start));
    }
    let joined = lines.join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut newline_run = 0usize;
    for ch in joined.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push('\n');
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    out
}

fn strip_non_list_indent(line: &str) -> &str {
    let rest = line.trim_start_matches([' ', '\t']);
    if rest.len() == line.len() {
        return line;
    }
    if rest.starts_with("- ") {
        return line;
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && rest[digits..].starts_with(". ") {
        return line;
    }
    rest
}

fn collapse_inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut seen_non_ws = false;
    let mut in_space = false;
    for ch in line.chars() {
        if matches!(ch, ' ' | '\t') {
            if seen_non_ws {
                if !in_space {
                    out.push(' ');
                    in_space = true;
                }
            } else {
                out.push(ch);
            }
        } else {
            seen_non_ws = true;
            in_space = false;
            out.push(ch);
        }
    }
    out
}

fn append_children(buf: &mut String, parent: ElementRef<'_>, bold: bool) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_markdown_text(buf, &normalize_text_node(&text.text)),
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(child) {
                    append_element(buf, el, bold);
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

fn normalize_text_node(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            prev_ws = false;
            out.push(ch);
        }
    }
    out
}

fn append_markdown_text(buf: &mut String, text: &str) {
    if text.starts_with(' ') {
        buf.push(' ');
    }
    buf.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        buf.push(' ');
    }
}

fn append_element(buf: &mut String, el: ElementRef<'_>, bold: bool) {
    let tag = el.value().name();
    match tag {
        "br" => buf.push('\n'),
        "b" | "strong" => append_emphasis(buf, el, if bold { "" } else { "**" }, true),
        "i" | "em" => append_emphasis(buf, el, "*", bold),
        "a" => append_link(buf, el, bold),
        "ul" | "ol" => append_list(buf, el, tag == "ol", bold),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            buf.push_str("\n\n");
            append_emphasis(buf, el, if bold { "" } else { "**" }, true);
            buf.push_str("\n\n");
        }
        _ if BLOCK_TAGS.contains(&tag) => {
            buf.push_str("\n\n");
            append_children(buf, el, bold);
            buf.push_str("\n\n");
        }
        _ => append_children(buf, el, bold),
    }
}

fn append_emphasis(buf: &mut String, el: ElementRef<'_>, marker: &str, bold: bool) {
    let mut content = String::new();
    append_children(&mut content, el, bold);
    let text = content.trim();
    if text.is_empty() {
        buf.push_str(&content);
        return;
    }
    let leading: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    buf.push_str(&leading);
    let after = el.next_sibling().and_then(|n| match n.value() {
        Node::Text(t) => normalize_text_node(&t.text).chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(buf.chars().last().is_some_and(char::is_alphanumeric)
        && text.chars().next().is_some_and(is_punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric)
        && text.chars().last().is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        buf.push_str(marker);
        buf.push_str(text);
        buf.push_str(marker);
    } else {
        buf.push_str(text);
    }
    buf.push_str(&trailing);
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn append_link(buf: &mut String, el: ElementRef<'_>, bold: bool) {
    let mut content = String::new();
    append_children(&mut content, el, bold);
    let text = content.trim();
    if text.is_empty() {
        buf.push_str(&content);
        return;
    }
    let leading: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    buf.push_str(&leading);
    let url = el
        .attr("href")
        .map(str::trim)
        .and_then(|href| Url::parse(href).ok())
        .map_or_default(String::from);
    if !url.starts_with("http") || text.contains('\n') {
        buf.push_str(text);
    } else {
        if buf.ends_with('!') {
            buf.pop();
            buf.push_str("\\!");
        }
        let encoded = url
            .replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('`', "%60");
        buf.push('[');
        buf.push_str(text);
        buf.push_str("](");
        buf.push_str(&encoded);
        buf.push(')');
    }
    buf.push_str(&trailing);
}

fn append_list(buf: &mut String, list: ElementRef<'_>, ordered: bool, bold: bool) {
    buf.push_str("\n\n");
    for child in list.children() {
        match child.value() {
            Node::Text(text) => {
                append_markdown_text(buf, &normalize_text_node(&text.text));
                buf.push_str("\n\n");
            }
            Node::Element(e) if e.name() != "li" => {
                if let Some(el) = ElementRef::wrap(child) {
                    append_element(buf, el, bold);
                    buf.push_str("\n\n");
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
    let mut index = 0usize;
    for child in list.children() {
        if let Node::Element(e) = child.value()
            && e.name() == "li"
            && let Some(item) = ElementRef::wrap(child)
        {
            index += 1;
            let marker = if ordered {
                format!("{index}. ")
            } else {
                "- ".to_owned()
            };
            let mut item_buf = String::new();
            append_children(&mut item_buf, item, bold);
            let text = indent_continuation(item_buf.trim(), marker.len());
            if !text.is_empty() {
                buf.push_str(&marker);
                buf.push_str(&text);
                buf.push('\n');
            }
        }
    }
    buf.push('\n');
}

fn indent_continuation(text: &str, width: usize) -> String {
    let indent = " ".repeat(width);
    let mut out = String::with_capacity(text.len());
    let mut in_break = false;
    for ch in text.chars() {
        if ch == '\n' {
            if !in_break {
                out.push('\n');
                out.push_str(&indent);
                in_break = true;
            }
        } else {
            in_break = false;
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_released_description_and_alt_titles() {
        let result = build_description(
            Some(2024),
            Some("<p>Hello <strong>world</strong>!<br>Next line</p>"),
            Some("Alt One"),
        );
        assert_eq!(
            result.as_deref(),
            Some(
                "**Released:** 2024\n\nHello **world**!\nNext line\n\n**Alternative Names:**\n- Alt One"
            )
        );
    }

    #[test]
    fn escapes_markdown_syntax_and_paired_backticks() {
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
        assert_eq!(escape_markdown("a `b c"), "a `b c");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
    }

    #[test]
    fn returns_none_when_all_fields_empty() {
        assert_eq!(build_description(None, Some("   "), Some("  ")), None);
    }
}
