use scraper::{ElementRef, Node};
use url::Url;

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "details",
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
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tr",
    "ul",
];

fn is_actually_whitespace(ch: char) -> bool {
    ch == '\u{a0}' || ch.is_ascii_whitespace()
}

fn escape_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_block(line: &str) -> String {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let rest: String = chars.collect();
    let marker = match first {
        '>' | '#' | '~' | '=' | '|' | ':' => true,
        '-' | '+' => rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t'),
        _ => false,
    };
    if marker {
        format!("\\{first}{rest}")
    } else {
        line.to_owned()
    }
}

#[must_use]
pub(crate) fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        out.push_str(&escape_block(&escape_syntax(line)));
    }
    out
}

fn normalize_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut leading = false;
    let mut pending = false;
    for ch in raw.chars() {
        if is_actually_whitespace(ch) {
            if out.is_empty() {
                leading = true;
            } else {
                pending = true;
            }
        } else {
            if leading {
                out.push(' ');
                leading = false;
            }
            if pending {
                out.push(' ');
                pending = false;
            }
            out.push(ch);
        }
    }
    if out.is_empty() {
        if leading {
            out.push(' ');
        }
    } else if pending {
        out.push(' ');
    }
    out
}

fn append_text(out: &mut String, raw: &str) {
    let normalized = normalize_text(raw);
    if normalized.starts_with(' ') {
        out.push(' ');
    }
    let inner = normalized.trim_matches(' ');
    out.push_str(&escape_syntax(inner));
    if normalized.len() > 1 && normalized.ends_with(' ') {
        out.push(' ');
    }
}

fn append_children(parent: ElementRef<'_>, out: &mut String, bold: bool, base: &Url) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_text(out, &text.text),
            Node::Element(element) => {
                let Some(child) = ElementRef::wrap(child) else {
                    continue;
                };
                append_element(child, element.name(), out, bold, base);
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn append_element(child: ElementRef<'_>, name: &str, out: &mut String, bold: bool, base: &Url) {
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(child, "**", out, bold, base),
        "i" | "em" => append_emphasis(child, "*", out, bold, base),
        "a" => append_link(child, out, bold, base),
        "ul" => append_list(child, false, out, bold, base),
        "ol" => append_list(child, true, out, bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(child, "**", out, bold, base);
            out.push_str("\n\n");
        }
        "img" | "script" | "style" | "noscript" => {}
        name => {
            let block = BLOCK_TAGS.contains(&name);
            if block {
                out.push_str("\n\n");
            }
            append_children(child, out, bold, base);
            if block {
                out.push_str("\n\n");
            }
        }
    }
}

fn append_emphasis(child: ElementRef<'_>, marker: &str, out: &mut String, bold: bool, base: &Url) {
    let mut content = String::new();
    append_children(child, &mut content, true, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    if !text.contains('\n') && !bold {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_link(child: ElementRef<'_>, out: &mut String, bold: bool, base: &Url) {
    let mut content = String::new();
    append_children(child, &mut content, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let href = child.attr("href").map_or("", str::trim);
    let url = base.join(href).map_or_else(|_| href.to_owned(), Into::into);
    if url.starts_with("http") && !text.contains('\n') {
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&url));
        out.push(')');
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn append_list(child: ElementRef<'_>, ordered: bool, out: &mut String, bold: bool, base: &Url) {
    out.push_str("\n\n");
    for item in child.children() {
        let is_item = matches!(item.value(), Node::Element(element) if element.name() == "li");
        if !is_item && let Some(item) = ElementRef::wrap(item) {
            append_children(item, out, bold, base);
            out.push_str("\n\n");
        }
    }
    let items: Vec<ElementRef<'_>> = child.children().filter_map(ElementRef::wrap).collect();
    let items: Vec<ElementRef<'_>> = items
        .into_iter()
        .filter(|item| item.value().name() == "li")
        .collect();
    for (index, item) in items.iter().enumerate() {
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let mut text = String::new();
        append_children(*item, &mut text, bold, base);
        let text = collapse_line_breaks(text.trim(), marker.len());
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn collapse_line_breaks(text: &str, indent: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0;
    for ch in text.chars() {
        if ch == '\n' {
            newlines += 1;
            continue;
        }
        if newlines > 0 {
            out.push('\n');
            for _ in 0..indent {
                out.push(' ');
            }
            newlines = 0;
        }
        out.push(ch);
    }
    if newlines > 0 {
        out.push('\n');
    }
    out
}

fn collapse_inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut spaces: usize = 0;
    for ch in line.chars() {
        if ch == ' ' || ch == '\t' {
            spaces += 1;
            continue;
        }
        if spaces > 0 {
            let count = if spaces >= 2 && !out.is_empty() {
                1
            } else {
                spaces
            };
            for _ in 0..count {
                out.push(' ');
            }
            spaces = 0;
        }
        out.push(ch);
    }
    for _ in 0..spaces {
        out.push(' ');
    }
    out
}

fn starts_list_item(line: &str) -> bool {
    line.starts_with("- ")
        || line
            .split_once(". ")
            .is_some_and(|(number, _)| number.chars().all(|ch| ch.is_ascii_digit()))
}

fn finalize(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        let trimmed = line.trim_start_matches([' ', '\t']);
        let kept = if starts_list_item(trimmed) {
            line
        } else {
            trimmed
        };
        lines.push(collapse_inner_spaces(kept));
    }
    let joined = lines.join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut newlines = 0;
    for ch in joined.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines > 2 {
                continue;
            }
        } else {
            newlines = 0;
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

#[must_use]
pub(crate) fn to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let mut out = String::new();
    append_children(element, &mut out, false, base);
    finalize(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn render(html: &str) -> String {
        let doc = Html::parse_document(html);
        let element = doc
            .select(&scraper::Selector::parse("div").unwrap())
            .next()
            .unwrap();
        let base = Url::parse("https://example.org/").unwrap();
        to_markdown(element, &base)
    }

    #[test]
    fn paragraphs_are_separated_and_scripts_dropped() {
        assert_eq!(
            render("<div><p>one</p><p><script>alert(1)</script></p></div>"),
            "one"
        );
        assert_eq!(render("<div><p>one</p><p>two</p></div>"), "one\n\ntwo");
    }

    #[test]
    fn inline_markdown_is_escaped() {
        assert_eq!(render("<div><p>a * b [c]</p></div>"), "a \\* b \\[c\\]");
    }

    #[test]
    fn bold_and_links_become_markdown() {
        let base = Url::parse("https://example.org/").unwrap();
        let doc = Html::parse_document("<div><b>bold</b> <a href='/x'>link</a></div>");
        let element = doc
            .select(&scraper::Selector::parse("div").unwrap())
            .next()
            .unwrap();
        assert_eq!(
            to_markdown(element, &base),
            "**bold** [link](https://example.org/x)"
        );
    }

    #[test]
    fn escape_markdown_keeps_text_plain() {
        assert_eq!(
            escape_markdown("JINX：ジンクス Vận xui"),
            "JINX：ジンクス Vận xui"
        );
        assert_eq!(escape_markdown("## heading"), "\\## heading");
    }
}
