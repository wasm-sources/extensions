use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Html, Node};

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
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
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "p",
    "pre",
    "section",
    "table",
    "tfoot",
    "ul",
    "ol",
];

fn replace(text: &str, pattern: &LazyLock<Option<Regex>>, template: &str) -> String {
    pattern.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, template).into_owned(),
    )
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let stripped = replace(text, &MARKDOWN_INDENT, "");
    let inline = replace(&stripped, &MARKDOWN_INLINE, "\\$0");
    let block = escape_block_markers(&inline);
    escape_backticks(&block)
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && text[index + 1..].contains('`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_block_markers(text: &str) -> String {
    text.split('\n')
        .map(escape_block_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn followed_by_space(chars: &[char], index: usize) -> bool {
    chars.get(index).is_none_or(|ch| ch.is_whitespace())
}

fn escape_block_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let Some(first) = chars.first() else {
        return String::new();
    };
    if *first == '>' {
        return format!("\\{line}");
    }
    if matches!(first, '-' | '+') && followed_by_space(&chars, 1) {
        return format!("\\{line}");
    }
    if chars.starts_with(&['~', '~', '~']) {
        return format!("\\{line}");
    }
    if *first == '#' {
        let count = chars.iter().take_while(|ch| **ch == '#').count();
        if count <= 6 && followed_by_space(&chars, count) {
            return format!("\\{line}");
        }
    }
    if first.is_ascii_digit() {
        let digits = chars.iter().take_while(|ch| ch.is_ascii_digit()).count();
        if digits <= 9
            && matches!(chars.get(digits), Some('.' | ')'))
            && followed_by_space(&chars, digits + 1)
        {
            let mut out: String = chars.iter().take(digits).collect();
            out.push('\\');
            out.extend(chars.iter().skip(digits));
            return out;
        }
    }
    if matches!(first, '-' | '=' | ':' | '|' | '~')
        && chars
            .iter()
            .all(|ch| matches!(ch, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    line.to_owned()
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        self.add(
            text.map(str::trim)
                .filter(|text| !text.is_empty())
                .map(escape_markdown)
                .as_deref(),
        );
        self
    }

    #[cfg(test)]
    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) -> &mut Self {
        let rendered = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(rendered.as_deref());
        self
    }

    fn add(&mut self, section: Option<&str>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section.to_owned());
        self.last_is_inline = false;
    }

    #[cfg(test)]
    fn add_inline(&mut self, text: Option<&str>) {
        let Some(text) = text else { return };
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(text);
            }
        } else {
            self.sections.push(text.to_owned());
            self.last_is_inline = true;
        }
    }

    pub(crate) fn build(&self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

pub(crate) fn html_to_markdown(fragment: &str) -> Option<String> {
    let document = Html::parse_fragment(fragment);
    let body = document.root_element();
    let mut out = String::new();
    append_children(&mut out, body);
    let cleaned = normalize_lines(&out);
    let collapsed = collapse_blank_lines(&cleaned);
    let trimmed = collapsed.trim();
    (!trimmed.is_empty()).then(|| escape_backticks(trimmed))
}

fn normalize_lines(text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| inner_spaces(trim_line_end(trim_line_start(line))))
        .collect();
    lines.join("\n")
}

fn trim_line_end(line: &str) -> &str {
    line.trim_end_matches([' ', '\t'])
}

fn trim_line_start(line: &str) -> &str {
    let stripped = line.trim_start_matches([' ', '\t']);
    if stripped.starts_with("- ") || is_numbered_item(stripped) {
        line
    } else {
        stripped
    }
}

fn is_numbered_item(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

fn inner_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut run = 0;
    for ch in line.chars() {
        if ch == ' ' || ch == '\t' {
            run += 1;
            continue;
        }
        if run > 0 {
            if run > 1 && !out.is_empty() {
                out.push(' ');
            } else {
                out.extend(std::iter::repeat_n(' ', run));
            }
        }
        run = 0;
        out.push(ch);
    }
    out
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0;
    for ch in text.chars() {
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

fn append_children(out: &mut String, element: ElementRef<'_>) {
    for child in element.children() {
        append_node(out, child.value(), ElementRef::wrap(child));
    }
}

fn append_node(out: &mut String, value: &Node, element: Option<ElementRef<'_>>) {
    match value {
        Node::Text(text) => append_text(out, text.text.as_ref()),
        Node::Element(data) => {
            let Some(handle) = element else {
                return;
            };
            let tag = data.name();
            match tag {
                "br" => out.push('\n'),
                "b" | "strong" => {
                    out.push_str("**");
                    append_children(out, handle);
                    out.push_str("**");
                }
                "i" | "em" => {
                    out.push('*');
                    append_children(out, handle);
                    out.push('*');
                }
                _ => {
                    if BLOCK_TAGS.contains(&tag) {
                        out.push_str("\n\n");
                        append_children(out, handle);
                        out.push_str("\n\n");
                    } else {
                        append_children(out, handle);
                    }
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

fn append_text(out: &mut String, text: &str) {
    let normalized = normalize_whitespace(text);
    if normalized.is_empty() {
        return;
    }
    out.push_str(&replace(&normalized, &MARKDOWN_INLINE, "\\$0"));
}

fn normalize_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_breaks_and_entities_to_markdown() {
        assert_eq!(
            html_to_markdown("#アニメ&nbsp;#ミステリー\r<br>人は死なない。"),
            Some("#アニメ #ミステリー\n人は死なない。".to_owned())
        );
        assert_eq!(html_to_markdown(""), None);
    }

    #[test]
    fn keeps_paragraphs_apart_and_drops_blank_runs() {
        assert_eq!(
            html_to_markdown("<p>one</p><p>two</p>"),
            Some("one\n\ntwo".to_owned())
        );
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("*bold* [x]"), "\\*bold\\* \\[x\\]");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("word #tag"), "word #tag");
    }

    #[test]
    fn joins_fields_on_one_line_after_a_description() {
        let mut builder = MarkdownDescription::default();
        builder
            .description(Some("  body  "))
            .field("出版社", Some("レジンコミックス"))
            .field("著作権", None);
        assert_eq!(
            builder.build(),
            Some("body\n\n**出版社:** レジンコミックス".to_owned())
        );

        builder.field("著作権", Some("©"));
        assert_eq!(
            builder.build(),
            Some("body\n\n**出版社:** レジンコミックス · **著作権:** ©".to_owned())
        );
    }
}
