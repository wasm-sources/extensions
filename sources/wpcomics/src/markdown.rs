#[cfg(test)]
use std::collections::HashSet;

use scraper::{ElementRef, Node};
use url::Url;

use crate::html::abs_url;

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

#[cfg(test)]
pub(crate) fn build_description(
    html_el: Option<ElementRef<'_>>,
    base: &Url,
    keep_newlines: bool,
    alt_titles: &[String],
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(el) = html_el {
        let md = to_markdown(el, base, keep_newlines);
        if !md.trim().is_empty() {
            sections.push(md);
        }
    }
    if let Some(alt_section) = format_alt_titles(alt_titles) {
        sections.push(alt_section);
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

#[cfg(test)]
fn format_alt_titles(titles: &[String]) -> Option<String> {
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for raw in titles {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_owned()) {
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

#[cfg(test)]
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

pub(crate) fn to_markdown(el: ElementRef<'_>, base: &Url, keep_newlines: bool) -> String {
    let mut buf = String::new();
    append_children(&mut buf, el, base, false, keep_newlines);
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

fn append_children(
    buf: &mut String,
    parent: ElementRef<'_>,
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_text_node(buf, &text.text, keep_newlines),
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(child) {
                    append_element(buf, el, base, bold, keep_newlines);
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

fn append_text_node(buf: &mut String, raw: &str, keep_newlines: bool) {
    if keep_newlines {
        for (index, line) in raw.replace("\r\n", "\n").split('\n').enumerate() {
            if index > 0 {
                buf.push('\n');
            }
            append_markdown_text(buf, &normalize_text_node(line));
        }
    } else {
        append_markdown_text(buf, &normalize_text_node(raw));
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

fn append_element(
    buf: &mut String,
    el: ElementRef<'_>,
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    let tag = el.value().name();
    match tag {
        "br" => buf.push('\n'),
        "b" | "strong" => {
            append_emphasis(
                buf,
                el,
                base,
                if bold { "" } else { "**" },
                true,
                keep_newlines,
            );
        }
        "i" | "em" => append_emphasis(buf, el, base, "*", bold, keep_newlines),
        "a" => append_link(buf, el, base, bold, keep_newlines),
        "ul" | "ol" => append_list(buf, el, base, tag == "ol", bold, keep_newlines),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            buf.push_str("\n\n");
            append_emphasis(
                buf,
                el,
                base,
                if bold { "" } else { "**" },
                true,
                keep_newlines,
            );
            buf.push_str("\n\n");
        }
        _ if BLOCK_TAGS.contains(&tag) => {
            buf.push_str("\n\n");
            append_children(buf, el, base, bold, keep_newlines);
            buf.push_str("\n\n");
        }
        _ => append_children(buf, el, base, bold, keep_newlines),
    }
}

fn append_emphasis(
    buf: &mut String,
    el: ElementRef<'_>,
    base: &Url,
    marker: &str,
    bold: bool,
    keep_newlines: bool,
) {
    let mut content = String::new();
    append_children(&mut content, el, base, bold, keep_newlines);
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

fn append_link(buf: &mut String, el: ElementRef<'_>, base: &Url, bold: bool, keep_newlines: bool) {
    let mut content = String::new();
    append_children(&mut content, el, base, bold, keep_newlines);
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
    let raw_href = el.attr("href").map_or_default(str::trim);
    let mut url = abs_url(base, el, "href");
    if raw_href.starts_with("http") && !raw_href.ends_with('/') && url.ends_with('/') {
        url.pop();
    }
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

fn append_list(
    buf: &mut String,
    list: ElementRef<'_>,
    base: &Url,
    ordered: bool,
    bold: bool,
    keep_newlines: bool,
) {
    buf.push_str("\n\n");
    for child in list.children() {
        match child.value() {
            Node::Text(text) => {
                append_text_node(buf, &text.text, keep_newlines);
                buf.push_str("\n\n");
            }
            Node::Element(e) if e.name() != "li" => {
                if let Some(el) = ElementRef::wrap(child) {
                    append_element(buf, el, base, bold, keep_newlines);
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
    for child in list.children().filter_map(ElementRef::wrap) {
        if child.value().name() != "li" {
            continue;
        }
        index += 1;
        let marker = if ordered {
            format!("{index}. ")
        } else {
            "- ".to_owned()
        };
        let mut item_buf = String::new();
        append_children(&mut item_buf, child, base, bold, keep_newlines);
        let text = item_buf.trim();
        if !text.is_empty() {
            let indent = " ".repeat(marker.len());
            let mut collapsed = String::new();
            let mut in_nl = false;
            for ch in text.chars() {
                if ch == '\n' {
                    if !in_nl {
                        collapsed.push('\n');
                        collapsed.push_str(&indent);
                        in_nl = true;
                    }
                } else {
                    in_nl = false;
                    collapsed.push(ch);
                }
            }
            buf.push_str(&marker);
            buf.push_str(&collapsed);
            buf.push('\n');
        }
    }
    buf.push('\n');
}

#[cfg(test)]
mod tests {
    use scraper::{Html, Selector};

    use super::*;

    #[test]
    fn formats_description_with_alt_titles() {
        let html = Html::parse_document("<p>Hello <b>world</b>!</p>");
        let sel = Selector::parse("p").unwrap();
        let base = Url::parse("https://example.com").unwrap();
        let desc = build_description(
            html.select(&sel).next(),
            &base,
            false,
            &["Alt One".to_owned(), "Alt One".to_owned()],
        );
        assert_eq!(
            desc.as_deref(),
            Some("Hello **world**!\n\n**Alternative Names:**\n- Alt One")
        );
    }

    #[test]
    fn escapes_paired_backticks_only() {
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
        assert_eq!(escape_markdown("a `b c"), "a `b c");
    }
}
