use std::fmt::Write;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

use crate::parse::resolve;

static WHITESPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[ \t\r\n\x0c\u{a0}]+").ok());
static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:\s|$)|[-+](?:\s|$)|~{3}|[-=:|~][-=:|~ \t]*$)").ok()
});
static ORDERED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])(\s|$)").ok());
static BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

pub(crate) fn render(element: ElementRef<'_>, base: &Url) -> String {
    let raw = children(element, false, base);
    let cleaned = raw.lines().map(clean_line).collect::<Vec<_>>().join("\n");
    let cleaned = replace(BLANK_LINES.as_ref(), &cleaned, "\n\n");
    let cleaned = cleaned.trim();
    let mut output = String::new();
    for (index, ch) in cleaned.char_indices() {
        if ch == '\x60' && cleaned[index + 1..].contains('\x60') {
            output.push('\\');
        }
        output.push(ch);
    }
    output
}

fn clean_line(line: &str) -> String {
    let line = line.trim_end_matches([' ', '\t']);
    let trimmed = line.trim_start_matches([' ', '\t']);
    let indentation = line.len() - trimmed.len();
    let keep_indent = trimmed.starts_with("- ")
        || trimmed.split_once(". ").is_some_and(|(head, _)| {
            !head.is_empty() && head.bytes().all(|byte| byte.is_ascii_digit())
        });
    let mut output = if keep_indent {
        " ".repeat(indentation)
    } else {
        String::new()
    };
    let mut space = false;
    for ch in trimmed.chars() {
        if matches!(ch, ' ' | '\t') {
            if !space {
                output.push(ch);
            }
            space = true;
        } else {
            output.push(ch);
            space = false;
        }
    }
    output
}

fn replace(regex: Option<&Regex>, text: &str, replacement: &str) -> String {
    regex.map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, replacement).into_owned(),
    )
}

fn append_text(output: &mut String, text: &str) {
    let text = replace(
        WHITESPACE.as_ref(),
        &text.replace(['\u{200b}', '\u{ad}'], ""),
        " ",
    );
    if text.starts_with(' ') {
        output.push(' ');
    }
    let escaped = replace(INLINE.as_ref(), text.trim_matches(' '), r"\$0");
    let escaped = replace(BLOCK.as_ref(), &escaped, r"\$0");
    output.push_str(&replace(ORDERED.as_ref(), &escaped, r"$1\$2$3"));
    if text.len() > 1 && text.ends_with(' ') {
        output.push(' ');
    }
}

fn children(element: ElementRef<'_>, bold: bool, base: &Url) -> String {
    let mut output = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_text(&mut output, text),
            Node::Element(_) => {
                if let Some(child) = ElementRef::wrap(child) {
                    append_element(&mut output, child, bold, base);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    output
}

fn append_element(output: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    match element.value().name() {
        "br" => output.push('\n'),
        "b" | "strong" => emphasis(output, element, if bold { "" } else { "**" }, true, base),
        "i" | "em" => emphasis(output, element, "*", bold, base),
        "a" => link(output, element, bold, base),
        "ul" | "ol" => list(output, element, bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            output.push_str("\n\n");
            emphasis(output, element, if bold { "" } else { "**" }, true, base);
            output.push_str("\n\n");
        }
        "img" | "script" | "style" => {}
        "div" | "p" | "section" | "article" | "blockquote" | "pre" | "hr" | "table" | "li" => {
            output.push_str("\n\n");
            output.push_str(&children(element, bold, base));
            output.push_str("\n\n");
        }
        _ => output.push_str(&children(element, bold, base)),
    }
}

fn around_text(output: &mut String, content: &str, append: impl FnOnce(&mut String, &str)) {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        output.push_str(content);
        return;
    }
    output.push_str(&content[..content.len() - content.trim_start().len()]);
    append(output, trimmed);
    output.push_str(&content[content.trim_end().len()..]);
}

fn punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn emphasis(output: &mut String, element: ElementRef<'_>, marker: &str, bold: bool, base: &Url) {
    let content = children(element, bold, base);
    let next = element.next_sibling().and_then(|next| match next.value() {
        Node::Text(text) => text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    around_text(output, &content, |output, text| {
        let blocks_opening = output
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
            && text.chars().next().is_some_and(punctuation);
        let blocks_closing = next.is_some_and(char::is_alphanumeric)
            && text.chars().next_back().is_some_and(punctuation);
        if !blocks_opening && !blocks_closing && !text.contains('\n') {
            output.push_str(marker);
            output.push_str(text);
            output.push_str(marker);
        } else {
            output.push_str(text);
        }
    });
}

fn link(output: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    let content = children(element, bold, base);
    let url = element
        .attr("href")
        .map_or_else(String::new, |href| resolve(base, href));
    around_text(output, &content, |output, text| {
        if !url.starts_with("http") || text.contains('\n') {
            output.push_str(text);
            return;
        }
        if output.ends_with('!') {
            output.insert(output.len() - 1, '\\');
        }
        let url = url
            .replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('\x60', "%60");
        let _formatted = write!(output, "[{text}]({url})");
    });
}

fn list(output: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    output.push_str("\n\n");
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_text(output, text),
            Node::Element(tag) if tag.name() != "li" => {
                if let Some(child) = ElementRef::wrap(child) {
                    append_element(output, child, bold, base);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => continue,
        }
        output.push_str("\n\n");
    }
    let items = element
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|item| item.value().name() == "li");
    for (index, item) in items.enumerate() {
        let marker = if element.value().name() == "ol" {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let content = children(item, bold, base);
        let text = content.trim();
        if !text.is_empty() {
            let continuation = format!("\n{}", " ".repeat(marker.len()));
            let text = text
                .split('\n')
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(&continuation);
            let _formatted = writeln!(output, "{marker}{text}");
        }
    }
    output.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::{Html, Selector};

    #[test]
    fn preserves_inline_markup_and_escapes_literal_markers() {
        let fragment =
            Html::parse_fragment("<p>A <b>bold</b> * note<br><a href='/artist'>Author</a></p>");
        let element = fragment
            .select(&Selector::parse("p").unwrap())
            .next()
            .unwrap();
        let base = Url::parse("https://example.org/story/").unwrap();
        assert_eq!(
            render(element, &base),
            "A **bold** \\* note\n[Author](https://example.org/artist)"
        );
    }
}
