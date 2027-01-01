use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Html, Node};

const SEPARATOR: &str = "---";

static BLANK_LINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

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
        let Some(text) = section.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        self.sections.push(text);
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

    pub(crate) fn rating(&mut self, rating: Option<f64>, votes: Option<i32>) -> &mut Self {
        let Some(value) = rating.filter(|v| v.is_finite()) else {
            return self;
        };
        let number = format_rating_number(value);
        let stars = rating_stars(value, 10.0);
        let mut text = format!("{stars} {number}");
        if let Some(count) = votes {
            let _formatted = write!(text, " ({count})");
        }
        self.add(Some(text));
        self.last_is_rating = true;
        self
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let joined: Vec<String> = facts
            .iter()
            .filter_map(|f| f.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .map(escape_markdown)
            .collect();
        if !joined.is_empty() {
            self.add_inline(Some(joined.join(" · ")));
        }
        self
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) -> &mut Self {
        if let Some(v) = value.map(str::trim).filter(|s| !s.is_empty()) {
            self.add_inline(Some(format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(v)
            )));
        }
        self
    }

    pub(crate) fn separator(&mut self) -> &mut Self {
        self.add(Some(SEPARATOR.to_owned()));
        self
    }

    pub(crate) fn description_html(
        &mut self,
        html: Option<&str>,
        keep_newlines: bool,
    ) -> &mut Self {
        let Some(raw) = html else {
            return self;
        };
        let frag = Html::parse_fragment(raw);
        let md = html_to_markdown(frag.root_element(), keep_newlines);
        self.add(Some(md));
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) -> &mut Self {
        let mut seen = HashSet::new();
        let mut lines = Vec::new();
        for t in titles {
            let trimmed = t.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                lines.push(format!("- {}", escape_markdown(trimmed)));
            }
        }
        if !lines.is_empty() {
            let mut out = "**Alternative Names:**\n".to_owned();
            out.push_str(&lines.join("\n"));
            self.add(Some(out));
        }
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
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

fn format_rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let s = format!("{rounded:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(crate) fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Preserve the upstream numeric rounding and conversion rules"
    )]
    let halves = ((rating * 10.0 / max - 0.5).ceil() as i32).clamp(0, 10) as usize;
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5usize.saturating_sub(halves.div_ceil(2));
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}

pub(crate) fn escape_markdown(text: &str) -> String {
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
        out.push_str(&escape_block_prefix(&escaped));
    }
    escape_backticks(&out)
}

fn escape_block_prefix(line: &str) -> String {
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
            && (hashes == bytes.len()
                || line
                    .get(hashes..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
        {
            return format!("\\{line}");
        }
    }
    if matches!(first, b'-' | b'+')
        && (bytes.len() == 1
            || line
                .get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if matches!(first, b'-' | b'=' | b':' | b'|' | b'~')
        && line
            .bytes()
            .all(|b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && let Some(&punct) = bytes.get(digits)
        && matches!(punct, b'.' | b')')
        && (digits + 1 == bytes.len() || line[digits + 1..].starts_with(char::is_whitespace))
    {
        let mut s = String::with_capacity(line.len() + 1);
        s.push_str(&line[..digits]);
        s.push('\\');
        s.push_str(&line[digits..]);
        return s;
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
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

fn html_to_markdown(root: ElementRef<'_>, keep_newlines: bool) -> String {
    let mut raw = String::new();
    append_children(root, keep_newlines, &mut raw);
    let mut cleaned = String::with_capacity(raw.len());
    for (idx, line) in raw.split('\n').enumerate() {
        if idx > 0 {
            cleaned.push('\n');
        }
        let no_end = line.trim_end_matches([' ', '\t']);
        let trimmed = no_end.trim_start_matches([' ', '\t']);
        cleaned.push_str(trimmed);
    }
    let collapsed = BLANK_LINES_RE.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "\n\n").into_owned(),
    );
    escape_backticks(collapsed.trim())
}

fn append_children(parent: ElementRef<'_>, keep_newlines: bool, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(text) => {
                let s = text.text.as_ref();
                if keep_newlines {
                    let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
                    for (i, part) in normalized.split('\n').enumerate() {
                        if i > 0 {
                            out.push('\n');
                        }
                        let collapsed = collapse_spaces(part);
                        out.push_str(&escape_markdown_inline(&collapsed));
                    }
                } else {
                    let collapsed = collapse_spaces_with_newlines(s);
                    out.push_str(&escape_markdown_inline(&collapsed));
                }
            }
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(node) {
                    match el.value().name() {
                        "script" | "style" => {}
                        "br" => out.push('\n'),
                        "b" | "strong" => {
                            let mut inner = String::new();
                            append_children(el, keep_newlines, &mut inner);
                            let t = inner.trim();
                            if !t.is_empty() {
                                out.push_str("**");
                                out.push_str(t);
                                out.push_str("**");
                            }
                        }
                        "i" | "em" => {
                            let mut inner = String::new();
                            append_children(el, keep_newlines, &mut inner);
                            let t = inner.trim();
                            if !t.is_empty() {
                                out.push('*');
                                out.push_str(t);
                                out.push('*');
                            }
                        }
                        "p" | "div" | "blockquote" | "section" | "article" | "li" => {
                            out.push_str("\n\n");
                            append_children(el, keep_newlines, out);
                            out.push_str("\n\n");
                        }
                        _ => append_children(el, keep_newlines, out),
                    }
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

fn escape_markdown_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn collapse_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_ws = false;
    for ch in input.chars() {
        if matches!(ch, ' ' | '\t') {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn collapse_spaces_with_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_ws = false;
    for ch in input.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_stars_and_description() {
        assert_eq!(rating_stars(9.13, 10.0), "★★★★✬");
        assert_eq!(rating_stars(10.0, 10.0), "★★★★★");
        assert_eq!(rating_stars(0.0, 10.0), "☆☆☆☆☆");
    }
}
