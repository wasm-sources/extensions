use std::collections::HashSet;

use scraper::{ElementRef, Node};
use url::Url;

use crate::html::abs_url;

const SEPARATOR: &str = "---";

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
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
    "tfoot",
    "ul",
];

pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownBuilder {
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
            last_is_rating: false,
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|s| !s.trim().is_empty()) else {
            return;
        };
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

    pub(crate) fn rating(&mut self, rating: Option<f64>) -> &mut Self {
        if let Some(value) = rating.filter(|v| v.is_finite()) {
            let number = format_rating(value);
            let stars = rating_stars(value, 10.0);
            self.add(Some(format!("{stars} {number}")));
            self.last_is_rating = true;
        }
        self
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let joined = facts
            .iter()
            .filter_map(|item| item.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline((!joined.is_empty()).then_some(joined));
        self
    }

    pub(crate) fn description_html(
        &mut self,
        el: Option<ElementRef<'_>>,
        base: &Url,
        keep_newlines: bool,
    ) -> &mut Self {
        self.add(el.map(|node| to_markdown(node, base, keep_newlines)));
        self
    }

    pub(crate) fn markdown(&mut self, value: Option<&str>) -> &mut Self {
        self.add(value.map(|s| s.trim().to_owned()));
        self
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) -> &mut Self {
        let formatted = value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|v| format!("**{}:** {}", escape_markdown(label), escape_markdown(v)));
        self.add_inline(formatted);
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: Vec<String>, label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .into_iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && seen.insert(t.clone()))
            .map(|t| escape_markdown(&t))
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    pub(crate) fn separator(&mut self) -> &mut Self {
        self.add(Some(SEPARATOR.to_owned()));
        self
    }

    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::new();
        for section in self.sections {
            if section != SEPARATOR
                || (!kept.is_empty() && kept.last().map(String::as_str) != Some(SEPARATOR))
            {
                kept.push(section);
            }
        }
        if kept.last().map(String::as_str) == Some(SEPARATOR) {
            kept.pop();
        }
        let joined = kept.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&str> = items
        .iter()
        .map(String::as_str)
        .filter(|line| !line.trim().is_empty())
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

fn format_rating(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "halves is clamped to 0.0..=10.0"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5 - halves.div_ceil(2);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(input))
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let escaped_inline = escape_inline(trimmed);
        out.push_str(&escape_block_start(&escaped_inline));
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

fn escape_block_start(line: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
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
    if (line.starts_with('-') || line.starts_with('+'))
        && (line.len() == 1
            || line
                .get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
    {
        return format!("\\{line}");
    }
    if matches!(
        line.as_bytes().first(),
        Some(b'-' | b'=' | b':' | b'|' | b'~')
    ) && line
        .bytes()
        .all(|b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some((prefix, suffix)) = line.split_at_checked(digits)
        && let Some(rest) = suffix.strip_prefix(['.', ')'])
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return format!("{prefix}\\{suffix}");
    }
    line.to_owned()
}

fn escape_markdown_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '`' && chars.get(idx + 1..).is_some_and(|rest| rest.contains(&'`')) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(crate) fn to_markdown(el: ElementRef<'_>, base: &Url, keep_newlines: bool) -> String {
    let mut raw = String::new();
    append_children(&mut raw, el, base, false, keep_newlines);
    let cleaned = normalize_markdown(&raw);
    escape_markdown_backticks(&cleaned)
}

fn normalize_markdown(input: &str) -> String {
    let mut lines = Vec::new();
    for line in input.split('\n') {
        let no_end = line.trim_end_matches([' ', '\t']);
        let stripped = strip_non_list_indent(no_end);
        lines.push(collapse_inner_spaces(&stripped));
    }
    let joined = lines.join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut newlines = 0usize;
    for ch in joined.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push('\n');
            }
        } else {
            newlines = 0;
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

fn strip_non_list_indent(line: &str) -> String {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if trimmed.len() == line.len() {
        return line.to_owned();
    }
    if trimmed.starts_with("- ") {
        return line.to_owned();
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && trimmed[digits..].starts_with(". ") {
        return line.to_owned();
    }
    trimmed.to_owned()
}

fn collapse_inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut seen_non_space = false;
    let mut in_space = false;
    for ch in line.chars() {
        if matches!(ch, ' ' | '\t') {
            if seen_non_space {
                if !in_space {
                    out.push(' ');
                    in_space = true;
                }
            } else {
                out.push(ch);
            }
        } else {
            seen_non_space = true;
            in_space = false;
            out.push(ch);
        }
    }
    out
}

fn append_children(
    out: &mut String,
    parent: ElementRef<'_>,
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    for child in parent.children() {
        append_node(
            out,
            child.value(),
            ElementRef::wrap(child),
            base,
            bold,
            keep_newlines,
        );
    }
}

fn append_node(
    out: &mut String,
    value: &Node,
    element: Option<ElementRef<'_>>,
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    match value {
        Node::Text(text) => {
            if keep_newlines {
                for (index, line) in text.text.lines().enumerate() {
                    if index > 0 {
                        out.push('\n');
                    }
                    let normalized = normalize_text_node(line);
                    append_markdown_text(out, &normalized);
                }
            } else {
                let normalized = normalize_text_node(&text.text);
                append_markdown_text(out, &normalized);
            }
        }
        Node::Element(el_data) => {
            let Some(el) = element else {
                return;
            };
            let tag = el_data.name();
            match tag {
                "br" => out.push('\n'),
                "b" | "strong" => {
                    append_emphasis(
                        out,
                        el,
                        base,
                        if bold { "" } else { "**" },
                        true,
                        keep_newlines,
                    );
                }
                "i" | "em" => append_emphasis(out, el, base, "*", bold, keep_newlines),
                "a" => append_link(out, el, base, bold, keep_newlines),
                "ul" | "ol" => append_list(out, el, base, tag == "ol", bold, keep_newlines),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    out.push_str("\n\n");
                    append_emphasis(
                        out,
                        el,
                        base,
                        if bold { "" } else { "**" },
                        true,
                        keep_newlines,
                    );
                    out.push_str("\n\n");
                }
                _ if BLOCK_TAGS.contains(&tag) => {
                    out.push_str("\n\n");
                    append_children(out, el, base, bold, keep_newlines);
                    out.push_str("\n\n");
                }
                _ => append_children(out, el, base, bold, keep_newlines),
            }
        }
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::ProcessingInstruction(_) => {}
    }
}

fn normalize_text_node(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn append_markdown_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn append_emphasis(
    out: &mut String,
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
        out.push_str(&content);
        return;
    }
    let lead: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    let trail: String = content
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    out.push_str(&lead);
    let after = el.next_sibling().and_then(|sib| match sib.value() {
        Node::Text(t) => normalize_text_node(&t.text).chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let prev = out.chars().last();
    let first = text.chars().next();
    let last = text.chars().last();
    let opens = !(prev.is_some_and(char::is_alphanumeric) && first.is_some_and(is_punct));
    let closes = !(after.is_some_and(char::is_alphanumeric) && last.is_some_and(is_punct));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&trail);
}

fn is_punct(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn append_link(out: &mut String, el: ElementRef<'_>, base: &Url, bold: bool, keep_newlines: bool) {
    let mut content = String::new();
    append_children(&mut content, el, base, bold, keep_newlines);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    let trail: String = content
        .chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    out.push_str(&lead);
    let url = abs_url(base, el, "href");
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        let encoded = url
            .replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('`', "%60");
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encoded);
        out.push(')');
    }
    out.push_str(&trail);
}

fn append_list(
    out: &mut String,
    el: ElementRef<'_>,
    base: &Url,
    ordered: bool,
    bold: bool,
    keep_newlines: bool,
) {
    out.push_str("\n\n");
    for child in el.children() {
        let is_li = matches!(child.value(), Node::Element(e) if e.name() == "li");
        if !is_li {
            append_node(
                out,
                child.value(),
                ElementRef::wrap(child),
                base,
                bold,
                keep_newlines,
            );
            out.push_str("\n\n");
        }
    }
    let mut index = 0usize;
    for child in el.children().filter_map(ElementRef::wrap) {
        if child.value().name() != "li" {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut item = String::new();
        append_children(&mut item, child, base, bold, keep_newlines);
        let trimmed = item.trim();
        if !trimmed.is_empty() {
            let indent = format!("\n{}", " ".repeat(marker.len()));
            let collapsed = collapse_newlines(trimmed, &indent);
            out.push_str(&marker);
            out.push_str(&collapsed);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn collapse_newlines(input: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_nl = false;
    for ch in input.chars() {
        if ch == '\n' {
            if !in_nl {
                out.push_str(replacement);
                in_nl = true;
            }
        } else {
            out.push(ch);
            in_nl = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    #[test]
    fn builds_rating_info_separator_and_alt_titles() {
        let base = Url::parse("https://example.org/").unwrap();
        let doc = Html::parse_document("<div id='s'><p>Hello <b>world</b></p></div>");
        let el = doc.root_element();
        let mut builder = MarkdownBuilder::new();
        builder
            .rating(Some(8.5))
            .info(&[Some("Japan".to_owned()), Some("2024".to_owned())])
            .separator()
            .description_html(Some(el), &base, false)
            .alt_titles(vec!["Alt A".to_owned(), "Alt A".to_owned()], "Alt");
        assert_eq!(
            builder.build().as_deref(),
            Some("★★★★☆ 8.5\nJapan · 2024\n\n---\n\nHello **world**\n\n**Alt:**\n- Alt A")
        );
        assert_eq!(rating_stars(8.6, 10.0), "★★★★✬");
    }
}
