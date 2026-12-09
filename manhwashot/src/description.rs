use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use unicode_general_category::{GeneralCategory, get_general_category};
use url::Url;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());
static MARKDOWN_INNER_SPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\S)[ \t]{2,}").ok());
static MARKDOWN_LINE_BREAKS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());
static MARKDOWN_BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

fn escape_markdown_syntax(input: &str) -> String {
    let s = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let s = MARKDOWN_INLINE
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    let s = MARKDOWN_BLOCK_START
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    MARKDOWN_ORDERED_LIST
        .as_ref()
        .map_or(s.clone(), |re| re.replace_all(&s, r"$1\$2$3").into_owned())
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (idx, ch) in input.char_indices() {
        if ch == '`' && bytes[idx + 1..].contains(&b'`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to 0..=10 before the cast"
    )]
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5usize.saturating_sub(halves.div_ceil(2)))
    )
}

fn rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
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

#[derive(Default)]
pub struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    pub fn rating(&mut self, value: Option<f64>, max: f64, votes: Option<i64>) -> &mut Self {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return self;
        };
        let votes = votes.map_or_else(String::new, |votes| format!(" ({votes})"));
        self.add(Some(format!(
            "{} {}{votes}",
            rating_stars(value, max),
            rating_number(value)
        )));
        self.last_is_rating = true;
        self
    }

    pub fn description_html(&mut self, element: Option<ElementRef<'_>>, base: &Url) -> &mut Self {
        self.add(element.map(|element| element_to_markdown(element, base)));
        self
    }

    pub fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    pub fn build(&self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}

pub fn element_to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let mut raw = String::new();
    append_markdown_children(&mut raw, element, false, base);
    let cleaned = normalise_markdown_lines(&raw);
    let cleaned = MARKDOWN_INNER_SPACE.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "$1 ").into_owned(),
    );
    let cleaned = MARKDOWN_BLANK_LINES.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "\n\n").into_owned(),
    );
    escape_backticks(cleaned.trim())
}

fn normalise_markdown_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed_end = line.trim_end_matches([' ', '\t']);
        let rest = trimmed_end.trim_start_matches([' ', '\t']);
        if keep_indent(rest) {
            out.push_str(trimmed_end);
        } else {
            out.push_str(rest);
        }
    }
    out
}

fn keep_indent(after_spaces: &str) -> bool {
    if after_spaces.starts_with("- ") {
        return true;
    }
    let digits = after_spaces.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && after_spaces[digits..].starts_with(". ")
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{A0}') {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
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

fn append_markdown_children(out: &mut String, parent: ElementRef<'_>, bold: bool, base: &Url) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_markdown_text(out, &normalise_whitespace(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_markdown_element(out, element, bold, base);
                }
            }
            _ => {}
        }
    }
}

fn append_markdown_element(out: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    let tag = element.value().name();
    match tag {
        "br" => out.push('\n'),
        "b" | "strong" => {
            let marker = if bold { "" } else { "**" };
            append_markdown_emphasis(out, element, marker, true, base);
        }
        "i" | "em" => append_markdown_emphasis(out, element, "*", bold, base),
        "a" => append_markdown_link(out, element, bold, base),
        "ul" | "ol" => append_markdown_list(out, element, tag == "ol", bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            let marker = if bold { "" } else { "**" };
            append_markdown_emphasis(out, element, marker, true, base);
            out.push_str("\n\n");
        }
        _ if crate::html::is_block(tag) => {
            out.push_str("\n\n");
            append_markdown_children(out, element, bold, base);
            out.push_str("\n\n");
        }
        _ => append_markdown_children(out, element, bold, base),
    }
}

fn is_letter_or_digit(ch: char) -> bool {
    matches!(
        get_general_category(ch),
        GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter
            | GeneralCategory::DecimalNumber
    )
}

fn is_punctuation(ch: char) -> bool {
    !is_letter_or_digit(ch) && !ch.is_whitespace()
}

fn append_markdown_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: &Url,
) {
    let mut content = String::new();
    append_markdown_children(&mut content, element, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead_len = content.len() - content.trim_start().len();
    let trail_start = content.trim_end().len();
    out.push_str(&content[..lead_len]);
    let after = element
        .next_sibling()
        .and_then(|sibling| match sibling.value() {
            Node::Text(text) => normalise_whitespace(&text.text).chars().next(),
            _ => None,
        });
    let prev = out.chars().last();
    let first = text.chars().next();
    let last = text.chars().last();
    let opens = !(prev.is_some_and(is_letter_or_digit) && first.is_some_and(is_punctuation));
    let closes = !(after.is_some_and(is_letter_or_digit) && last.is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[trail_start..]);
}

fn jsoup_abs_url(base: &Url, href: &str) -> Option<String> {
    let joined = base.join(href).ok()?;
    Some(joined.to_string())
}

fn append_markdown_link(out: &mut String, link: ElementRef<'_>, bold: bool, base: &Url) {
    let mut content = String::new();
    append_markdown_children(&mut content, link, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead_len = content.len() - content.trim_start().len();
    let trail_start = content.trim_end().len();
    out.push_str(&content[..lead_len]);
    let absolute = link
        .attr("href")
        .map(str::trim)
        .filter(|href| !href.is_empty())
        .and_then(|href| jsoup_abs_url(base, href))
        .unwrap_or_default();
    if !absolute.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&absolute));
        out.push(')');
    }
    out.push_str(&content[trail_start..]);
}

fn append_markdown_list(
    out: &mut String,
    list: ElementRef<'_>,
    ordered: bool,
    bold: bool,
    base: &Url,
) {
    out.push_str("\n\n");
    for child in list.children() {
        let is_item = matches!(child.value(), Node::Element(element) if element.name() == "li");
        if !is_item {
            match child.value() {
                Node::Text(text) => append_markdown_text(out, &normalise_whitespace(&text.text)),
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_markdown_element(out, element, bold, base);
                    }
                }
                _ => {}
            }
            out.push_str("\n\n");
        }
    }
    let mut index = 0_usize;
    for child in list.children() {
        let Some(item) = ElementRef::wrap(child) else {
            continue;
        };
        if item.value().name() != "li" {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut item_text = String::new();
        append_markdown_children(&mut item_text, item, bold, base);
        let trimmed = item_text.trim();
        let replacement = format!("\n{}", " ".repeat(marker.len()));
        let text = MARKDOWN_LINE_BREAKS.as_ref().map_or_else(
            || trimmed.to_owned(),
            |re| re.replace_all(trimmed, replacement.as_str()).into_owned(),
        );
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}
