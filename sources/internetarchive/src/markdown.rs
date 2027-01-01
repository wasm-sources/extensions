use std::fmt::Write as _;

use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

const INLINE_CHARS: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

fn escape_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_line(line.trim_start_matches([' ', '\t']), &mut out);
    }
    out
}

fn escape_line(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let digits = chars
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    let list_marker = (1..=9).contains(&digits)
        && matches!(chars.get(digits), Some('.' | ')'))
        && chars.get(digits + 1).is_none_or(char::is_ascii_whitespace);
    if block_start(&chars) || rule(&chars) {
        out.push('\\');
    }
    for (index, character) in chars.iter().enumerate() {
        if list_marker && index == digits {
            out.push('\\');
        }
        if INLINE_CHARS.contains(character) {
            out.push('\\');
        }
        out.push(*character);
    }
}

fn block_start(chars: &[char]) -> bool {
    let Some(first) = chars.first() else {
        return false;
    };
    let next = chars.get(1).copied();
    let spaced = |offset: usize| chars.get(offset).is_none_or(char::is_ascii_whitespace);
    match first {
        '>' => true,
        '#' => {
            let hashes = chars
                .iter()
                .take_while(|character| **character == '#')
                .count();
            hashes <= 6 && spaced(hashes)
        }
        '-' | '+' => spaced(1),
        '~' => next == Some('~') && chars.get(2) == Some(&'~'),
        _ => false,
    }
}

fn rule(chars: &[char]) -> bool {
    !chars.is_empty()
        && chars
            .iter()
            .all(|character| "-=:|~ \t".contains(*character))
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('`') {
        out.push_str(&rest[..position]);
        let tail = &rest[position + 1..];
        if tail.contains('`') {
            out.push('\\');
        }
        out.push('`');
        rest = tail;
    }
    out.push_str(rest);
    out
}

pub(crate) fn to_markdown(element: ElementRef<'_>, base: Option<&Url>) -> String {
    let mut out = String::new();
    append_children(&mut out, element, false, base);
    normalize(&out)
}

fn append_children(out: &mut String, parent: ElementRef<'_>, bold: bool, base: Option<&Url>) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_text(out, &normalised_whitespace(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(out, element, bold, base);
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

fn append_element(out: &mut String, element: ElementRef<'_>, bold: bool, base: Option<&Url>) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => {
            append_emphasis(out, element, if bold { "" } else { "**" }, true, base);
        }
        "i" | "em" => append_emphasis(out, element, "*", bold, base),
        "a" => append_link(out, element, bold, base),
        "ul" | "ol" => append_list(out, element, name == "ol", bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(out, element, if bold { "" } else { "**" }, true, base);
            out.push_str("\n\n");
        }
        _ => {
            if is_block(name) {
                out.push_str("\n\n");
                append_children(out, element, bold, base);
                out.push_str("\n\n");
            } else {
                append_children(out, element, bold, base);
            }
        }
    }
}

fn append_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_syntax(text.trim_matches(' ')));
    if text.chars().count() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn append_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: Option<&Url>,
) {
    let mut content = String::new();
    append_children(&mut content, element, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let after = element
        .next_sibling()
        .and_then(|node| match node.value() {
            Node::Text(text) => Some(normalised_whitespace(&text.text)),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .and_then(|text| text.chars().next());
    let opens = !(out.chars().last().is_some_and(is_alnum)
        && text.chars().next().is_some_and(is_punctuation));
    let closes = !(after.is_some_and(is_alnum) && text.chars().last().is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_link(out: &mut String, element: ElementRef<'_>, bold: bool, base: Option<&Url>) {
    let mut content = String::new();
    append_children(&mut content, element, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let url = base.map_or_else(String::new, |base| {
        element
            .attr("href")
            .map(str::trim)
            .filter(|href| !href.is_empty())
            .and_then(|href| base.join(href).ok())
            .map_or_else(String::new, Into::into)
    });
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            let position = out.len() - 1;
            out.insert(position, '\\');
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&url));
        out.push(')');
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn append_list(
    out: &mut String,
    element: ElementRef<'_>,
    ordered: bool,
    bold: bool,
    base: Option<&Url>,
) {
    out.push_str("\n\n");
    for child in element.children() {
        if matches!(child.value(), Node::Element(node) if node.name() == "li") {
            continue;
        }
        match child.value() {
            Node::Text(text) => append_text(out, &normalised_whitespace(&text.text)),
            Node::Element(_) => {
                if let Some(other) = ElementRef::wrap(child) {
                    append_element(out, other, bold, base);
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
    let items: Vec<ElementRef<'_>> = element
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|item| item.value().name() == "li")
        .collect();
    for (index, item) in items.into_iter().enumerate() {
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let mut content = String::new();
        append_children(&mut content, item, bold, base);
        let text = replace_line_breaks(content.trim(), marker.len());
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn replace_line_breaks(text: &str, indent: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\n' {
            while chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
            out.push_str(&" ".repeat(indent));
        } else {
            out.push(character);
        }
    }
    out
}

fn normalised_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_whitespace = false;
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\u{c}' | '\r' | '\u{a0}') {
            if last_was_whitespace {
                continue;
            }
            out.push(' ');
            last_was_whitespace = true;
        } else {
            out.push(character);
            last_was_whitespace = false;
        }
    }
    out
}

fn is_alnum(character: char) -> bool {
    character.is_alphanumeric()
}

fn is_punctuation(character: char) -> bool {
    !character.is_alphanumeric() && !character.is_whitespace()
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "header"
            | "hr"
            | "main"
            | "nav"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
    )
}

fn normalize(raw: &str) -> String {
    let mut stripped = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            stripped.push('\n');
        }
        let trimmed = line.trim_end_matches([' ', '\t']);
        let content = trimmed.trim_start_matches([' ', '\t']);
        if content.starts_with("- ") || ordered_item(content) {
            stripped.push_str(trimmed);
        } else {
            stripped.push_str(content);
        }
    }
    let inner = collapse_inner_spaces(&stripped);
    escape_backticks(collapse_blank_lines(&inner).trim())
}

fn ordered_item(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

fn collapse_inner_spaces(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(&character) = chars.get(index) {
        if character == ' ' || character == '\t' {
            let mut end = index;
            while matches!(chars.get(end), Some(' ' | '\t')) {
                end += 1;
            }
            let run = end - index;
            if run >= 2
                && out
                    .chars()
                    .last()
                    .is_some_and(|last| !last.is_ascii_whitespace())
            {
                out.push(' ');
            } else {
                for _ in 0..run {
                    out.push(character);
                }
            }
            index = end;
        } else {
            out.push(character);
            index += 1;
        }
    }
    out
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0;
    for character in text.chars() {
        if character == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(character);
            }
        } else {
            newlines = 0;
            out.push(character);
        }
    }
    out
}

pub(crate) fn description_from_html(html: &str, base_url: &str) -> Option<String> {
    let document = Html::parse_document(&format!("<html><body>{html}</body></html>"));
    let selector = Selector::parse("body").ok()?;
    let element = document.select(&selector).next();
    let base = Url::parse(base_url).ok();
    MarkdownDescription::default()
        .description(element, base.as_ref())
        .build()
}

const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownDescription {
    fn add(mut self, section: Option<String>) -> Self {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return self;
        };
        if section != SEPARATOR || self.sections.last().is_some_and(|last| last != SEPARATOR) {
            self.sections.push(section);
        }
        self.last_is_inline = false;
        self.last_is_rating = false;
        self
    }

    fn add_inline(mut self, text: Option<String>) -> Self {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return self;
        };
        if self.last_is_rating || self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(if self.last_is_rating { "\n" } else { " · " });
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
        self
    }

    #[must_use]
    pub(crate) fn rating(mut self, rating: Option<f64>, max: i32, votes: Option<usize>) -> Self {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return self;
        };
        let mut text = format!("{} {}", rating_stars(value, max), trimmed_number(value));
        if let Some(count) = votes {
            let _formatted = write!(text, " ({count})");
        }
        self = self.add(Some(text));
        self.last_is_rating = true;
        self
    }

    #[must_use]
    pub(crate) fn info(self, facts: &[Option<&str>]) -> Self {
        let parts: Vec<String> = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        self.add_inline(Some(parts.join(" · ")))
    }

    #[must_use]
    pub(crate) fn description(self, element: Option<ElementRef<'_>>, base: Option<&Url>) -> Self {
        self.add(element.map(|element| to_markdown(element, base)))
    }

    #[must_use]
    pub(crate) fn field(self, label: &str, values: &[String]) -> Self {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        let text = (!joined.is_empty()).then(|| {
            format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(&joined)
            )
        });
        self.add_inline(text)
    }

    #[must_use]
    pub(crate) fn links(self, links: &[(&str, Option<&str>)]) -> Self {
        let items: Vec<String> = links
            .iter()
            .filter_map(|(text, url)| {
                let url = url.filter(|url| !url.trim().is_empty())?;
                Some(format!(
                    "[{}]({})",
                    escape_markdown(text),
                    encode_markdown_url(url)
                ))
            })
            .collect();
        let section = (!items.is_empty()).then(|| format!("**Links:**\n- {}", items.join("\n- ")));
        self.add(section)
    }

    #[must_use]
    pub(crate) fn text(self, text: Option<String>) -> Self {
        self.add(text)
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let text = self.sections.join("\n\n");
        (!text.is_empty()).then_some(text)
    }
}

fn trimmed_number(value: f64) -> String {
    let mut text = format!("{value:.2}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

fn rating_stars(rating: f64, max: i32) -> String {
    let halves = (rating * 10.0 / f64::from(max) - 0.5)
        .ceil()
        .clamp(0.0, 10.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10"
    )]
    let halves = halves as i32;
    let mut stars = "★".repeat(usize::try_from(halves / 2).unwrap_or(0));
    if halves % 2 == 1 {
        stars.push('✬');
    }
    stars.push_str(&"☆".repeat(usize::try_from(5 - (halves + 1) / 2).unwrap_or(0)));
    stars
}

fn escape_markdown(text: &str) -> String {
    escape_backticks(&escape_syntax(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn markdown(html: &str) -> String {
        let document = Html::parse_document(&format!("<html><body>{html}</body></html>"));
        let selector = scraper::Selector::parse("body").expect("selector");
        let element = document.select(&selector).next().expect("body element");
        to_markdown(element, None)
    }

    #[test]
    fn paragraphs_become_blank_line_separated_sections() {
        assert_eq!(markdown("<p>one</p><p>two</p>"), "one\n\ntwo");
    }

    #[test]
    fn emphasis_and_nbsp_collapse_like_jsoup() {
        assert_eq!(markdown("<p><em>a&nbsp;b</em></p><p>c</p>"), "*a b*\n\nc");
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(
            markdown("<p>*a* [b] &lt;c&gt;</p>"),
            "\\*a\\* \\[b\\] \\<c>"
        );
        assert_eq!(markdown("<p># Heading</p>"), "\\# Heading");
        assert_eq!(markdown("<p>1. item</p>"), "1\\. item");
        assert_eq!(markdown("<p>`a` `b</p>"), "\\`a\\` `b");
    }
}
