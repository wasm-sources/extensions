use std::fmt::Write;

use scraper::{ElementRef, Node};
use url::Url;

use crate::html::{abs_url, is_block, normalized_text};

pub(crate) fn description(element: ElementRef<'_>, base: &Url) -> Option<String> {
    let rendered = children(element, base, false);
    let mut clean = Vec::new();
    for line in rendered.trim().lines() {
        let line = line.trim_end_matches([' ', '\t']);
        if !line.is_empty() || clean.last().is_some_and(|last: &String| !last.is_empty()) {
            clean.push(clean_line(line));
        }
    }
    let text = clean.join("\n");
    let text = text.trim();
    let mut ticks = text.matches('\x60').count();
    let mut result = String::new();
    for ch in text.chars() {
        if ch == '\x60' {
            ticks -= 1;
            if ticks != 0 {
                result.push('\\');
            }
        }
        result.push(ch);
    }
    (!result.is_empty()).then_some(result)
}

fn clean_line(line: &str) -> String {
    let body = line.trim_start_matches([' ', '\t']);
    let mut clean = String::new();
    if body.starts_with("- ")
        || numbered_marker(body).is_some_and(|index| body[index..].starts_with(". "))
    {
        clean.push_str(&line[..line.len() - body.len()]);
    }
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(ch, ' ' | '\t') && chars.next_if(|ch| matches!(ch, ' ' | '\t')).is_some() {
            while chars.next_if(|ch| matches!(ch, ' ' | '\t')).is_some() {}
            clean.push(' ');
        } else {
            clean.push(ch);
        }
    }
    clean
}

fn children(element: ElementRef<'_>, base: &Url, bold: bool) -> String {
    let mut out = String::new();
    append_children(&mut out, element, base, bold);
    out
}

fn append_children(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => append_text(out, &normalized_text(text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(node) {
                    append_element(out, element, base, bold);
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

fn append_element(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool) {
    match element.value().name() {
        "br" => out.push('\n'),
        "script" | "style" => {}
        "a" => append_inline(out, element, base, bold, None),
        "strong" | "b" => {
            append_inline(out, element, base, true, Some(if bold { "" } else { "**" }));
        }
        "i" | "em" => append_inline(out, element, base, bold, Some("*")),
        "ul" | "ol" => append_list(out, element, base, bold),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_inline(out, element, base, true, Some(if bold { "" } else { "**" }));
            out.push_str("\n\n");
        }
        tag if is_block(tag) => {
            out.push_str("\n\n");
            append_children(out, element, base, bold);
            out.push_str("\n\n");
        }
        _ => append_children(out, element, base, bold),
    }
}

fn append_inline(
    out: &mut String,
    element: ElementRef<'_>,
    base: &Url,
    bold: bool,
    marker: Option<&str>,
) {
    let content = children(element, base, bold);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    if let Some(marker) = marker {
        let after = element.next_sibling().and_then(|node| {
            node.value()
                .as_text()
                .and_then(|text| normalized_text(text).chars().next())
        });
        let opens = !(out.ends_with(char::is_alphanumeric) && text.starts_with(is_punctuation));
        let closes = !(after.is_some_and(char::is_alphanumeric) && text.ends_with(is_punctuation));
        if opens && closes && !text.contains('\n') {
            let _formatted = write!(out, "{marker}{text}{marker}");
        } else {
            out.push_str(text);
        }
    } else {
        let url = abs_url(base, element.attr("href").unwrap_or_default());
        if url.starts_with("http") && !text.contains('\n') {
            if out.ends_with('!') {
                out.insert(out.len() - 1, '\\');
            }
            let url = url.replace('(', "%28").replace(')', "%29");
            let _formatted = write!(out, "[{text}]({url})");
        } else {
            out.push_str(text);
        }
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn append_list(out: &mut String, list: ElementRef<'_>, base: &Url, bold: bool) {
    out.push_str("\n\n");
    for node in list.children() {
        match node.value() {
            Node::Text(text) => append_text(out, &normalized_text(text)),
            Node::Element(tag) if tag.name() != "li" => {
                if let Some(element) = ElementRef::wrap(node) {
                    append_element(out, element, base, bold);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => continue,
        }
        out.push_str("\n\n");
    }
    let ordered = list.value().name() == "ol";
    for (i, item) in list
        .child_elements()
        .filter(|item| item.value().name() == "li")
        .enumerate()
    {
        let marker = if ordered {
            format!("{}. ", i + 1)
        } else {
            "- ".to_owned()
        };
        let text = children(item, base, bold);
        let mut lines = text.trim().lines().filter(|line| !line.is_empty());
        if let Some(first) = lines.next() {
            let _formatted = writeln!(out, "{marker}{first}");
            for line in lines {
                let _formatted = writeln!(out, "{:width$}{line}", "", width = marker.len());
            }
        }
    }
    out.push('\n');
}

fn numbered_marker(text: &str) -> Option<usize> {
    let index = text.bytes().take_while(u8::is_ascii_digit).count();
    let tail = &text[index..];
    if (1..=9).contains(&index)
        && tail.starts_with(['.', ')'])
        && (tail.len() == 1 || tail.as_bytes().get(1)?.is_ascii_whitespace())
    {
        Some(index)
    } else {
        None
    }
}

fn append_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    let trimmed = text.trim_matches(' ');
    let headings = trimmed.bytes().take_while(|ch| *ch == b'#').count();
    let starts_block = trimmed.starts_with('>')
        || (trimmed.starts_with(['-', '+']) && trimmed[1..].starts_with(' '))
        || ((1..=6).contains(&headings)
            && (trimmed.len() == headings || trimmed[headings..].starts_with(' ')))
        || trimmed.starts_with("~~~")
        || (trimmed.starts_with(['-', '=', ':', '|', '~'])
            && trimmed
                .chars()
                .all(|ch| matches!(ch, '-' | '=' | ':' | '|' | '~' | ' ')));
    let escape_at = if starts_block {
        Some(0)
    } else {
        numbered_marker(trimmed)
    };
    for (index, ch) in trimmed.char_indices() {
        if escape_at == Some(index) || matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    #[test]
    fn keeps_inline_markup_and_escapes_literal_markdown() {
        let html = Html::parse_fragment("<p><a href='/a(b)'>+ Next</a><b> A_B </b><br>1. Text</p>");
        let paragraph = html.root_element().child_elements().next().unwrap();
        let base = Url::parse("https://example.com").unwrap();
        assert_eq!(
            description(paragraph, &base).as_deref(),
            Some("[\\+ Next](https://example.com/a%28b%29) **A\\_B**\n1\\. Text")
        );
    }
}
