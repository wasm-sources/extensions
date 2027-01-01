use scraper::{ElementRef, Node};

use crate::html::abs_url;

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "canvas",
    "caption",
    "col",
    "colgroup",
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
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "iframe",
    "li",
    "main",
    "menu",
    "nav",
    "noframes",
    "noscript",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
    "video",
];

pub(crate) fn element_to_markdown(element: ElementRef<'_>, base: &str) -> String {
    let mut raw = String::new();
    append_children(element, base, &mut raw);
    let lines: Vec<String> = raw
        .split('\n')
        .map(|line| {
            let no_end = line.trim_end_matches([' ', '\t']);
            strip_line_start(no_end).to_owned()
        })
        .collect();
    let joined = collapse_inner_spaces(&lines.join("\n"));
    let trimmed = collapse_blank_lines(&joined);
    escape_backticks(trimmed.trim())
}

fn append_children(parent: ElementRef<'_>, base: &str, out: &mut String) {
    for node in parent.children() {
        match node.value() {
            Node::Text(text) => append_text(out, &text.text),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(node) {
                    append_element(element, base, out);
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

fn append_element(element: ElementRef<'_>, base: &str, out: &mut String) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(element, base, out, "**"),
        "i" | "em" => append_emphasis(element, base, out, "*"),
        "a" => append_link(element, base, out),
        "ul" => append_list(element, base, out, false),
        "ol" => append_list(element, base, out, true),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(element, base, out, "**");
            out.push_str("\n\n");
        }
        other if BLOCK_ELEMENTS.contains(&other) => {
            out.push_str("\n\n");
            append_children(element, base, out);
            out.push_str("\n\n");
        }
        _ => append_children(element, base, out),
    }
}

fn append_text(out: &mut String, raw: &str) {
    let collapsed = collapse_whitespace(raw);
    let leading = raw.starts_with(char::is_whitespace);
    let trailing = raw.chars().count() > 1 && raw.ends_with(char::is_whitespace);
    if leading {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(&collapsed));
    if trailing {
        out.push(' ');
    }
}

fn append_emphasis(element: ElementRef<'_>, base: &str, out: &mut String, marker: &str) {
    let mut content = String::new();
    append_children(element, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let leading: String = content
        .chars()
        .take_while(|ch| ch.is_whitespace())
        .collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|ch| ch.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let after = element.next_sibling().and_then(|node| match node.value() {
        Node::Text(text) => text.text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(out.chars().last().is_some_and(char::is_alphanumeric)
        && text.chars().next().is_some_and(is_punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric)
        && text.chars().last().is_some_and(is_punctuation));
    out.push_str(&leading);
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&trailing);
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn append_link(element: ElementRef<'_>, base: &str, out: &mut String) {
    let mut content = String::new();
    append_children(element, base, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let leading: String = content
        .chars()
        .take_while(|ch| ch.is_whitespace())
        .collect();
    let trailing: String = content
        .chars()
        .rev()
        .take_while(|ch| ch.is_whitespace())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    out.push_str(&leading);
    let url = abs_url(base, element, "href");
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

fn append_list(element: ElementRef<'_>, base: &str, out: &mut String, ordered: bool) {
    out.push_str("\n\n");
    for node in element.children() {
        if node.value().as_element().is_none_or(|el| el.name() != "li") {
            if let Some(child) = ElementRef::wrap(node) {
                append_element(child, base, out);
            } else if let Node::Text(text) = node.value() {
                append_text(out, &text.text);
            }
            out.push_str("\n\n");
        }
    }
    let items: Vec<ElementRef<'_>> = element
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "li")
        .collect();
    for (index, item) in items.iter().enumerate() {
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let mut text = String::new();
        append_children(*item, base, &mut text);
        let text = replace_line_breaks(text.trim(), &" ".repeat(marker.len()));
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn replace_line_breaks(text: &str, indent: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_break = false;
    for ch in text.chars() {
        if ch == '\n' {
            if !in_break {
                out.push('\n');
                out.push_str(indent);
                in_break = true;
            }
        } else {
            in_break = false;
            out.push(ch);
        }
    }
    out
}

const SEPARATOR: &str = "---";

pub(crate) struct Builder {
    sections: Vec<String>,
}

impl Builder {
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(text) = section.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        self.sections.push(text);
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, max: i32) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        self.add(Some(format!(
            "{} {}",
            rating_stars(value, max),
            format_rating(value)
        )));
    }

    pub(crate) fn description(&mut self, text: Option<String>) {
        self.add(text);
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen: Vec<&str> = Vec::new();
        let mut lines = Vec::new();
        for title in titles {
            let trimmed = title.trim();
            if !trimmed.is_empty() && !seen.contains(&trimmed) {
                seen.push(trimmed);
                lines.push(format!("- {}", escape_markdown(trimmed)));
            }
        }
        if !lines.is_empty() {
            let mut out = format!("**{}:**\n", escape_markdown("Alternative Names"));
            out.push_str(&lines.join("\n"));
            self.add(Some(out));
        }
    }

    pub(crate) fn build(&self) -> Option<String> {
        let mut kept: Vec<&str> = Vec::new();
        for section in &self.sections {
            if section == SEPARATOR && (kept.is_empty() || kept.last() == Some(&SEPARATOR)) {
                continue;
            }
            kept.push(section);
        }
        if kept.last() == Some(&SEPARATOR) {
            kept.pop();
        }
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

fn rating_stars(rating: f64, max: i32) -> String {
    let halves = (rating * 10.0 / f64::from(max) - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to 0..=10 before the cast"
    )]
    let halves = halves.clamp(0.0, 10.0) as usize;
    let mut out = String::new();
    out.push_str(&"★".repeat(halves / 2));
    out.push_str(&"✬".repeat(halves % 2));
    out.push_str(&"☆".repeat(5 - halves.div_ceil(2)));
    out
}

fn format_rating(value: f64) -> String {
    let scaled = (value * 100.0).round() / 100.0;
    let text = format!("{scaled:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_owned()
}

pub(crate) fn escape_markdown(text: &str) -> String {
    escape_backticks(&escape_markdown_syntax(text))
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut previous_whitespace = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !previous_whitespace {
                out.push(' ');
                previous_whitespace = true;
            }
        } else {
            out.push(ch);
            previous_whitespace = false;
        }
    }
    out.trim_matches(' ').to_owned()
}

fn strip_line_start(line: &str) -> &str {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if trimmed.len() == line.len() {
        return line;
    }
    if trimmed.starts_with("- ") || is_numbered_marker(trimmed) {
        return line;
    }
    trimmed
}

fn is_numbered_marker(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return false;
    }
    let rest = &line[digits..];
    rest.starts_with(". ")
}

fn collapse_inner_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut run = 0;
    let mut previous_non_space = false;
    for ch in input.chars() {
        if ch == ' ' || ch == '\t' {
            run += 1;
            if run < 2 || !previous_non_space {
                out.push(ch);
            }
        } else {
            run = 0;
            previous_non_space = ch != '\n';
            out.push(ch);
        }
    }
    out
}

fn collapse_blank_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut newlines = 0;
    for ch in input.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(ch);
            }
        } else {
            newlines = 0;
            out.push(ch);
        }
    }
    out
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

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn escape_markdown_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let escaped: String = line
            .chars()
            .flat_map(|ch| {
                if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                    vec!['\\', ch]
                } else {
                    vec![ch]
                }
            })
            .collect();
        out.push_str(&escape_block_start(&escaped));
    }
    out
}

fn escape_block_start(line: &str) -> String {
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
            .all(|byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && let Some(&marker) = bytes.get(digits)
        && matches!(marker, b'.' | b')')
        && (digits + 1 == bytes.len() || line[digits + 1..].starts_with(char::is_whitespace))
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn markdown(html: &str) -> String {
        let fragment = Html::parse_fragment(html);
        element_to_markdown(fragment.root_element(), "https://animebbg.net/")
    }

    #[test]
    fn paragraphs_become_plain_text() {
        assert_eq!(markdown("<p>Hola <b>mundo</b></p>"), "Hola **mundo**");
    }

    #[test]
    fn line_breaks_are_kept() {
        assert_eq!(markdown("<div>a<br>b</div>"), "a\nb");
    }

    #[test]
    fn rating_renders_stars_and_a_short_number() {
        let mut builder = Builder::new();
        builder.rating(Some(5.0), 5);
        assert_eq!(builder.build().as_deref(), Some("★★★★★ 5"));
        let mut builder = Builder::new();
        builder.rating(Some(4.4), 5);
        assert_eq!(builder.build().as_deref(), Some("★★★★✬ 4.4"));
    }

    #[test]
    fn alt_titles_are_listed_once() {
        let mut builder = Builder::new();
        builder.alt_titles(&["A".to_owned(), " A ".to_owned(), "B".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("**Alternative Names:**\n- A\n- B")
        );
    }
}
