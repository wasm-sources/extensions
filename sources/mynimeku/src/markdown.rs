use std::collections::HashSet;

use scraper::{ElementRef, Node};
use url::Url;

use crate::html::abs_url;

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
    }

    pub(crate) fn description(&mut self, html: Option<ElementRef<'_>>, base: &Url) {
        let text = html.map(|el| element_to_markdown(el, base));
        self.add(text);
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list("Alternative Names", &items));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push_str("\n- ");
        out.push_str(line);
    }
    Some(out)
}

pub(crate) fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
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
        out.push_str(&escape_block_line(&escaped));
    }
    escape_backticks(&out)
}

fn escape_block_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return String::new();
    };
    if first == b'>' {
        return format!("\\{line}");
    }
    if first == b'#' {
        let hashes = bytes.iter().take_while(|&&byte| byte == b'#').count();
        if (1..=6).contains(&hashes)
            && bytes.get(hashes).is_none_or(|_| {
                line.get(hashes..)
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
            .all(|&byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes
        .iter()
        .take_while(|&&byte| byte.is_ascii_digit())
        .count();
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

fn escape_backticks(text: &str) -> String {
    let Some(last) = text.rfind('`') else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && index < last {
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
    append_children(el, false, base, &mut raw);
    let cleaned = clean_lines(&raw);
    collapse_blank_lines(&cleaned).trim().to_owned()
}

fn collapse_blank_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut newlines = 0;
    for ch in input.chars() {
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
    out
}

fn clean_lines(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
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

fn starts_with_ordered_marker(text: &str) -> bool {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && text[digits..].starts_with(". ")
}

fn collapse_inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut seen_non_whitespace = false;
    let mut whitespace_run = 0;
    for ch in line.chars() {
        if matches!(ch, ' ' | '\t') {
            if seen_non_whitespace {
                whitespace_run += 1;
            } else {
                out.push(ch);
            }
        } else {
            if whitespace_run > 0 {
                out.push(' ');
                whitespace_run = 0;
            }
            seen_non_whitespace = true;
            out.push(ch);
        }
    }
    out
}

fn normalize_text_node(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_whitespace = false;
    for ch in input.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            if !last_was_whitespace {
                out.push(' ');
                last_was_whitespace = true;
            }
        } else {
            out.push(ch);
            last_was_whitespace = false;
        }
    }
    out
}

fn append_children(parent: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(text) => {
                let normalized = normalize_text_node(text.text.as_ref());
                append_text(&normalized, out);
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(node) {
                    append_element(el, bold, base, out);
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

fn append_element(el: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    match el.value().name() {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(el, if bold { "" } else { "**" }, true, base, out),
        "i" | "em" => append_emphasis(el, "*", bold, base, out),
        "a" => append_link(el, bold, base, out),
        "ul" => append_list(el, false, bold, base, out),
        "ol" => append_list(el, true, bold, base, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(el, if bold { "" } else { "**" }, true, base, out);
            out.push_str("\n\n");
        }
        tag if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_children(el, bold, base, out);
            out.push_str("\n\n");
        }
        _ => append_children(el, bold, base, out),
    }
}

fn append_text(text: &str, out: &mut String) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn leading_whitespace(text: &str) -> String {
    text.chars().take_while(|ch| ch.is_whitespace()).collect()
}

fn trailing_whitespace(text: &str) -> String {
    text.chars()
        .rev()
        .take_while(|ch| ch.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn append_emphasis(el: ElementRef<'_>, marker: &str, bold: bool, base: &Url, out: &mut String) {
    let mut content = String::new();
    append_children(el, bold, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&leading_whitespace(&content));
    let after = el.next_sibling().and_then(|sibling| match sibling.value() {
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
    out.push_str(&trailing_whitespace(&content));
}

fn encode_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn append_link(el: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    let mut content = String::new();
    append_children(el, bold, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&leading_whitespace(&content));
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
        out.push_str(&encode_url(&url));
        out.push(')');
    }
    out.push_str(&trailing_whitespace(&content));
}

fn replace_line_breaks(text: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for ch in text.chars() {
        if ch == '\n' {
            if !in_run {
                out.push_str(replacement);
                in_run = true;
            }
        } else {
            in_run = false;
            out.push(ch);
        }
    }
    out
}

fn append_list(el: ElementRef<'_>, ordered: bool, bold: bool, base: &Url, out: &mut String) {
    out.push_str("\n\n");
    for child in el.children() {
        let is_item = matches!(child.value(), Node::Element(element) if element.name() == "li");
        if is_item {
            continue;
        }
        match child.value() {
            Node::Text(text) => {
                let normalized = normalize_text_node(text.text.as_ref());
                append_text(&normalized, out);
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    append_element(child_el, bold, base, out);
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
    let mut item_index = 0;
    for child in el.children() {
        if let Some(item) = ElementRef::wrap(child)
            && item.value().name() == "li"
        {
            let marker = if ordered {
                format!("{}. ", item_index + 1)
            } else {
                "- ".to_owned()
            };
            item_index += 1;
            let mut item_text = String::new();
            append_children(item, bold, base, &mut item_text);
            let trimmed = item_text.trim();
            if !trimmed.is_empty() {
                let replacement = format!("\n{}", " ".repeat(marker.len()));
                out.push_str(&marker);
                out.push_str(&replace_line_breaks(trimmed, &replacement));
                out.push('\n');
            }
        }
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use scraper::{Html, Selector};

    use super::*;

    fn to_markdown(html: &str, css: &str) -> Option<String> {
        let doc = Html::parse_document(html);
        let selector = Selector::parse(css).ok()?;
        let el = doc.select(&selector).next();
        let base = Url::parse("https://www.mynimeku.com/komik/x/").ok()?;
        el.map(|el| element_to_markdown(el, &base))
    }

    #[test]
    fn paragraphs_are_separated_by_blank_lines() {
        let html = r#"<div class="entry"><p>First paragraph.</p>
<p>(Sumber: Irodori Comics)</p>
</div>"#;
        assert_eq!(
            to_markdown(html, ".entry").as_deref(),
            Some("First paragraph.\n\n(Sumber: Irodori Comics)")
        );
    }

    #[test]
    fn links_and_emphasis_survive() {
        let html =
            r#"<div class="entry"><p><strong>Intro</strong> see <a href="/a">here</a>.</p></div>"#;
        assert_eq!(
            to_markdown(html, ".entry").as_deref(),
            Some("**Intro** see [here](https://www.mynimeku.com/a).")
        );
    }

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("- list"), "\\- list");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("a *b* [c]"), "a \\*b\\* \\[c\\]");
        assert_eq!(escape_markdown("1. step"), "1\\. step");
    }

    #[test]
    fn alt_titles_are_deduplicated_and_escaped() {
        let mut builder = MarkdownDescription::new();
        builder.alt_titles(&[
            "One".to_owned(),
            " One ".to_owned(),
            "Two".to_owned(),
            String::new(),
        ]);
        assert_eq!(
            builder.build().as_deref(),
            Some("**Alternative Names:**\n- One\n- Two")
        );
    }

    #[test]
    fn description_and_alt_titles_join_with_a_blank_line() {
        let doc = Html::parse_document(r#"<div class="entry"><p>Body.</p></div>"#);
        let selector = Selector::parse(".entry").unwrap();
        let base = Url::parse("https://www.mynimeku.com/").unwrap();
        let mut builder = MarkdownDescription::new();
        builder.description(doc.select(&selector).next(), &base);
        builder.alt_titles(&["Other".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("Body.\n\n**Alternative Names:**\n- Other")
        );
    }
}
