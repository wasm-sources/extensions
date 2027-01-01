use std::collections::HashSet;

use scraper::{ElementRef, Node};
use url::Url;

use crate::abs_url;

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
}

impl MarkdownBuilder {
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
    }

    pub(crate) fn description_html(
        &mut self,
        element: Option<ElementRef<'_>>,
        base: &Url,
    ) -> &mut Self {
        self.add(element.map(|node| to_markdown(node, base, false)));
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: Vec<String>, label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .into_iter()
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty() && seen.insert(title.clone()))
            .map(|title| escape_markdown(&title))
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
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
    let hashes = line.bytes().take_while(|&byte| byte == b'#').count();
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
        .all(|byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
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

fn to_markdown(element: ElementRef<'_>, base: &Url, keep_newlines: bool) -> String {
    let mut raw = String::new();
    append_children(&mut raw, element, base, false, keep_newlines);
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
    element: ElementRef<'_>,
    base: &Url,
    marker: &str,
    bold: bool,
    keep_newlines: bool,
) {
    let mut content = String::new();
    append_children(&mut content, element, base, bold, keep_newlines);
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
    let after = element
        .next_sibling()
        .and_then(|sibling| match sibling.value() {
            Node::Text(text) => normalize_text_node(&text.text).chars().next(),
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

fn append_link(
    out: &mut String,
    element: ElementRef<'_>,
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    let mut content = String::new();
    append_children(&mut content, element, base, bold, keep_newlines);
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
    let url = abs_url(base, element, "href");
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
    element: ElementRef<'_>,
    base: &Url,
    ordered: bool,
    bold: bool,
    keep_newlines: bool,
) {
    out.push_str("\n\n");
    for child in element.children() {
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
    for child in element.children().filter_map(ElementRef::wrap) {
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
    let mut in_newline = false;
    for ch in input.chars() {
        if ch == '\n' {
            if !in_newline {
                out.push_str(replacement);
                in_newline = true;
            }
        } else {
            out.push(ch);
            in_newline = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use scraper::{Html, Selector};

    use super::*;

    fn base() -> Url {
        Url::parse("https://example.org/").unwrap()
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(
            escape_markdown("  *hello* `a` `b`"),
            r"\*hello\* \`a\` \`b`"
        );
        assert_eq!(
            escape_markdown("1. item\n# heading"),
            "1\\. item\n\\# heading"
        );
    }

    #[test]
    fn converts_an_element_to_markdown() {
        let doc = Html::parse_document(
            "<div id='s'><p>Hello <b>world</b></p><ul><li>One</li></ul></div>",
        );
        let element = doc.root_element();
        assert_eq!(
            to_markdown(element, &base(), false),
            "Hello **world**\n\n- One"
        );
    }

    #[test]
    fn builds_alt_titles_after_the_description() {
        let doc = Html::parse_document("<div><p>Synopsis</p></div>");
        let element = doc.select(&Selector::parse("p").unwrap()).next().unwrap();
        let mut builder = MarkdownBuilder::new();
        builder.description_html(Some(element), &base());
        builder.alt_titles(
            vec!["Alt A".to_owned(), "Alt A".to_owned()],
            "Alternative Names",
        );
        assert_eq!(
            builder.build().as_deref(),
            Some("Synopsis\n\n**Alternative Names:**\n- Alt A")
        );
    }
}
