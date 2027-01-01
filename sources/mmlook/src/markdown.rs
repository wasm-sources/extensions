use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

use crate::html::abs_url;

static BLANK_LINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());
static LINE_BREAKS_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());

pub(crate) fn build_description(
    field: Option<(&str, Option<&str>)>,
    html: Option<ElementRef<'_>>,
    base: &Url,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some((label, Some(value))) = field {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            sections.push(format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(trimmed)
            ));
        }
    }
    if let Some(el) = html {
        let md = element_to_markdown(el, base);
        if !md.trim().is_empty() {
            sections.push(md);
        }
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

pub(crate) fn escape_markdown(text: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(text))
}

fn normalize_jsoup_text_node(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_white = false;
    for ch in input.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}') {
            if !last_was_white {
                out.push(' ');
                last_was_white = true;
            }
        } else {
            out.push(ch);
            last_was_white = false;
        }
    }
    out
}

fn escape_markdown_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        out.push_str(&escape_markdown_block_line(&escaped));
    }
    out
}

fn escape_markdown_block_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return String::new();
    };
    if first == b'>' {
        return format!("\\{line}");
    }
    if first == b'#' {
        let hashes = bytes.iter().take_while(|&&b| b == b'#').count();
        if (1..=6).contains(&hashes)
            && bytes.get(hashes).is_none_or(|b| {
                b.is_ascii_whitespace()
                    || line
                        .get(hashes..)
                        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
            })
        {
            return format!("\\{line}");
        }
    }
    if matches!(first, b'-' | b'+')
        && bytes.get(1).is_none_or(|_| {
            line.get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if matches!(first, b'-' | b'=' | b':' | b'|' | b'~')
        && bytes
            .iter()
            .all(|&b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes.iter().take_while(|&&b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && bytes
            .get(digits + 1)
            .is_none_or(|_| line[digits + 1..].starts_with(char::is_whitespace))
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

fn escape_markdown_backticks(text: &str) -> String {
    let Some(last) = text.rfind('`') else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    for (idx, ch) in text.char_indices() {
        if ch == '`' && idx < last {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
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
            | "li"
            | "table"
            | "caption"
            | "thead"
            | "tfoot"
            | "tbody"
            | "colgroup"
            | "col"
            | "tr"
            | "th"
            | "td"
            | "video"
            | "audio"
            | "canvas"
            | "details"
            | "menu"
            | "plaintext"
            | "template"
            | "article"
            | "main"
            | "svg"
            | "math"
            | "center"
    )
}

pub(crate) fn element_to_markdown(el: ElementRef<'_>, base: &Url) -> String {
    let mut raw = String::new();
    append_markdown_children(el, false, base, &mut raw);
    let cleaned_lines = clean_markdown_lines(&raw);
    let collapsed = BLANK_LINES_RE.as_ref().map_or_else(
        || cleaned_lines.clone(),
        |re| re.replace_all(&cleaned_lines, "\n\n").into_owned(),
    );
    escape_markdown_backticks(collapsed.trim())
}

fn clean_markdown_lines(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (idx, line) in raw.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let no_end = line.trim_end_matches([' ', '\t']);
        let trimmed_start = no_end.trim_start_matches([' ', '\t']);
        let keep_indent =
            trimmed_start.starts_with("- ") || starts_with_ordered_marker(trimmed_start);
        let stage = if keep_indent { no_end } else { trimmed_start };
        out.push_str(&collapse_inner_spaces(stage));
    }
    out
}

fn starts_with_ordered_marker(s: &str) -> bool {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && s[digits..].starts_with(". ")
}

fn collapse_inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut seen_non_ws = false;
    let mut ws_run = 0usize;
    for ch in line.chars() {
        if matches!(ch, ' ' | '\t') {
            if seen_non_ws {
                ws_run += 1;
            } else {
                out.push(ch);
            }
        } else {
            if ws_run > 0 {
                out.push(' ');
                ws_run = 0;
            }
            seen_non_ws = true;
            out.push(ch);
        }
    }
    out
}

fn append_markdown_children(parent: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(text) => {
                let normalized = normalize_jsoup_text_node(text.text.as_ref());
                append_markdown_text(&normalized, out);
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(node) {
                    append_markdown_element(el, bold, base, out);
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

fn append_markdown_element(el: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    match el.value().name() {
        "br" => out.push('\n'),
        "b" | "strong" => {
            append_markdown_emphasis(el, if bold { "" } else { "**" }, true, base, out);
        }
        "i" | "em" => append_markdown_emphasis(el, "*", bold, base, out),
        "a" => append_markdown_link(el, bold, base, out),
        "ul" => append_markdown_list(el, false, bold, base, out),
        "ol" => append_markdown_list(el, true, bold, base, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_markdown_emphasis(el, if bold { "" } else { "**" }, true, base, out);
            out.push_str("\n\n");
        }
        tag if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_markdown_children(el, bold, base, out);
            out.push_str("\n\n");
        }
        _ => append_markdown_children(el, bold, base, out),
    }
}

fn append_markdown_text(text: &str, out: &mut String) {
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

fn append_markdown_emphasis(
    el: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: &Url,
    out: &mut String,
) {
    let mut content = String::new();
    append_markdown_children(el, bold, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let leading: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    out.push_str(&leading);
    let after = el.next_sibling().and_then(|sib| match sib.value() {
        Node::Text(t) => normalize_jsoup_text_node(t.text.as_ref()).chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let first_is_punct = text.chars().next().is_some_and(is_punctuation);
    let last_is_punct = text.chars().last().is_some_and(is_punctuation);
    let opens = !(out.chars().last().is_some_and(char::is_alphanumeric) && first_is_punct);
    let closes = !(after.is_some_and(char::is_alphanumeric) && last_is_punct);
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

fn append_markdown_link(el: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    let mut content = String::new();
    append_markdown_children(el, bold, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let leading: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    out.push_str(&leading);
    let url = abs_url(base, el, "href");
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

fn append_markdown_list(
    el: ElementRef<'_>,
    ordered: bool,
    bold: bool,
    base: &Url,
    out: &mut String,
) {
    out.push_str("\n\n");
    for child in el.children() {
        let is_li = matches!(child.value(), Node::Element(e) if e.name() == "li");
        if !is_li {
            match child.value() {
                Node::Text(text) => {
                    let normalized = normalize_jsoup_text_node(text.text.as_ref());
                    append_markdown_text(&normalized, out);
                }
                Node::Element(_) => {
                    if let Some(child_el) = ElementRef::wrap(child) {
                        append_markdown_element(child_el, bold, base, out);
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
    }
    let mut item_idx = 0usize;
    for child in el.children() {
        if let Some(item) = ElementRef::wrap(child)
            && item.value().name() == "li"
        {
            let marker = if ordered {
                format!("{}. ", item_idx + 1)
            } else {
                "- ".to_owned()
            };
            item_idx += 1;
            let mut item_text = String::new();
            append_markdown_children(item, bold, base, &mut item_text);
            let trimmed = item_text.trim();
            if !trimmed.is_empty() {
                let replacement = format!("\n{}", " ".repeat(marker.len()));
                let indented = LINE_BREAKS_RE.as_ref().map_or_else(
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
