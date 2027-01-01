use scraper::{ElementRef, Html, Node, Selector};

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

#[derive(Default)]
pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
}

impl MarkdownBuilder {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
    }

    #[cfg(test)]
    pub(crate) fn rating(&mut self, rating: Option<f64>, max: f64, votes: Option<i64>) {
        let Some(value) = rating.filter(|v| v.is_finite()) else {
            return;
        };
        let mut text = format!("{} {}", rating_stars(value, max), format_rating(value));
        if let Some(votes) = votes {
            text.push_str(" (");
            text.push_str(&votes.to_string());
            text.push(')');
        }
        self.add(Some(text));
    }

    pub(crate) fn description_html(&mut self, html: &str, keep_newlines: bool) {
        let doc = Html::parse_document(&format!("<html><body>{html}</body></html>"));
        let Ok(selector) = Selector::parse("body") else {
            return;
        };
        self.add(
            doc.select(&selector)
                .next()
                .map(|body| to_markdown(body, keep_newlines)),
        );
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join(
            "

",
        );
        (!joined.is_empty()).then_some(joined)
    }
}

#[cfg(test)]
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
#[cfg(test)]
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

pub(crate) fn to_markdown(el: ElementRef<'_>, keep_newlines: bool) -> String {
    let mut raw = String::new();
    append_children(&mut raw, el, false, keep_newlines);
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

fn append_children(out: &mut String, parent: ElementRef<'_>, bold: bool, keep_newlines: bool) {
    for child in parent.children() {
        append_node(
            out,
            child.value(),
            ElementRef::wrap(child),
            bold,
            keep_newlines,
        );
    }
}

fn append_node(
    out: &mut String,
    value: &Node,
    element: Option<ElementRef<'_>>,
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
                    append_emphasis(out, el, if bold { "" } else { "**" }, true, keep_newlines);
                }
                "i" | "em" => append_emphasis(out, el, "*", bold, keep_newlines),
                "a" => append_link(out, el, bold, keep_newlines),
                "ul" | "ol" => append_list(out, el, tag == "ol", bold, keep_newlines),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    out.push_str("\n\n");
                    append_emphasis(out, el, if bold { "" } else { "**" }, true, keep_newlines);
                    out.push_str("\n\n");
                }
                _ if BLOCK_TAGS.contains(&tag) => {
                    out.push_str("\n\n");
                    append_children(out, el, bold, keep_newlines);
                    out.push_str("\n\n");
                }
                _ => append_children(out, el, bold, keep_newlines),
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
    marker: &str,
    bold: bool,
    keep_newlines: bool,
) {
    let mut content = String::new();
    append_children(&mut content, el, bold, keep_newlines);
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

fn append_link(out: &mut String, el: ElementRef<'_>, bold: bool, keep_newlines: bool) {
    let mut content = String::new();
    append_children(&mut content, el, bold, keep_newlines);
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
    let url = el
        .attr("href")
        .map(str::trim)
        .filter(|href| href.starts_with("http"))
        .map_or_default(str::to_owned);
    if url.is_empty() || text.contains('\n') {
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
        append_children(&mut item, child, bold, keep_newlines);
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
    use super::*;

    #[test]
    fn builds_rating_and_description() {
        let mut builder = MarkdownBuilder::new();
        builder.rating(Some(4.914_212_919_896_641), 5.0, Some(1935));
        builder.description_html("<p>Hello <b>world</b><br><br>/ Alternatives: x</p>", false);
        assert_eq!(
            builder.build().as_deref(),
            Some("★★★★★ 4.91 (1935)\n\nHello **world**\n\n/ Alternatives: x")
        );
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown_syntax("*a* [b]"), "\\*a\\* \\[b\\]");
        assert_eq!(escape_markdown_syntax("1. item"), "1\\. item");
    }
}
