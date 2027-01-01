use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

static LINE_BREAKS_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());
static BLANK_LINES_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(raw) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return raw.to_owned();
    }
    base.join(raw).map_or_else(|_| String::new(), Into::into)
}

fn normalize_jsoup_text_node(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_was_white = false;
    for ch in input.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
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

pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownBuilder {
    #[must_use]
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

    pub(crate) fn rating(
        &mut self,
        rating: Option<f64>,
        max: i32,
        votes: Option<i32>,
    ) -> &mut Self {
        let Some(value) = rating.filter(|v| v.is_finite()) else {
            return self;
        };
        let stars = rating_stars(value, max);
        let number = format_rating(value);
        let suffix = votes.map_or_else(String::new, |count| format!(" ({count})"));
        self.add(Some(format!("{stars} {number}{suffix}")));
        self.last_is_rating = true;
        self
    }

    pub(crate) fn info(&mut self, fact: Option<&str>) -> &mut Self {
        let text = fact
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(escape_markdown);
        self.add_inline(text);
        self
    }

    pub(crate) fn description_html(
        &mut self,
        element: Option<ElementRef<'_>>,
        base: &Url,
    ) -> &mut Self {
        let markdown = element.map(|element| element_to_markdown(element, base));
        self.add(markdown);
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .filter(|t| seen.insert((*t).to_owned()))
            .map(escape_markdown)
            .filter(|t| !t.trim().is_empty())
            .collect();
        if !items.is_empty() {
            let mut out = format!("**{}:**", escape_markdown(label));
            for item in items {
                out.push_str("\n- ");
                out.push_str(&item);
            }
            self.add(Some(out));
        }
        self
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

#[must_use]
pub(crate) fn rating_stars(rating: f64, max: i32) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=10.0"
    )]
    let halves = (rating * 10.0 / f64::from(max) - 0.5)
        .ceil()
        .clamp(0.0, 10.0) as usize;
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

fn format_rating(value: f64) -> String {
    let neg = value.is_sign_negative() && value != 0.0;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "ratings are small finite numbers"
    )]
    let scaled = (value.abs() * 100.0 + 0.5).floor() as u64;
    let whole = scaled / 100;
    let frac = scaled % 100;
    let sign = if neg && scaled > 0 { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else if frac.is_multiple_of(10) {
        format!("{sign}{whole}.{}", frac / 10)
    } else {
        format!("{sign}{whole}.{frac:02}")
    }
}

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    let syntax = escape_markdown_syntax(input);
    escape_markdown_backticks(&syntax)
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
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
    out
}

fn escape_block_prefix(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '+')
    {
        let rest = &line[first.len_utf8()..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '=' | ':' | '|' | '~')
        && line
            .chars()
            .all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(marker) = rest.chars().next()
            && matches!(marker, '.' | ')')
        {
            let after = &rest[1..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return format!("{}\\{rest}", &line[..digits]);
            }
        }
    }
    line.to_owned()
}

fn escape_markdown_backticks(input: &str) -> String {
    let Some(last_tick) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len() + 2);
    for (idx, ch) in input.char_indices() {
        if ch == '`' && idx < last_tick {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_stars_and_numbers_match_kotlin() {
        assert_eq!(rating_stars(4.66, 5), "★★★★✬");
        assert_eq!(rating_stars(5.0, 5), "★★★★★");
        assert_eq!(rating_stars(4.5, 5), "★★★★✬");
        assert_eq!(format_rating(4.66), "4.66");
        assert_eq!(format_rating(5.0), "5");
        assert_eq!(format_rating(4.5), "4.5");
        assert_eq!(format_rating(4.665), "4.67");
    }

    #[test]
    fn builder_formats_rating_and_info() {
        let mut builder = MarkdownBuilder::new();
        builder.rating(Some(4.66), 5, Some(47)).info(Some("Año: 6"));
        assert_eq!(builder.build().as_deref(), Some("★★★★✬ 4.66 (47)\nAño: 6"));
    }

    #[test]
    fn escape_markdown_handles_blocks_and_backticks() {
        assert_eq!(escape_markdown("  *hi*"), "\\*hi\\*");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
        assert_eq!(escape_markdown("single `"), "single `");
    }
}
