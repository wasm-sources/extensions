use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};

static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static LINE_END_SPACE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)[ \t]+$").ok());
static BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

#[must_use]
pub(crate) fn escape_markdown(raw: &str) -> String {
    let dedented = INDENT
        .as_ref()
        .map_or_else(|| raw.to_owned(), |re| re.replace_all(raw, "").into_owned());
    let inlined = INLINE.as_ref().map_or_else(
        || dedented.clone(),
        |re| re.replace_all(&dedented, "\\$0").into_owned(),
    );
    escape_backticks(&inlined)
}

fn escape_backticks(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    for (index, character) in chars.iter().enumerate() {
        if *character == '`'
            && chars
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*character);
    }
    out
}

#[derive(Default)]
pub(crate) struct DescriptionBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl DescriptionBuilder {
    #[must_use]
    pub(crate) fn info(self, facts: &[String]) -> Self {
        self.add_inline(
            facts
                .iter()
                .map(|fact| escape_markdown(fact.trim()))
                .filter(|fact| !fact.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
        )
    }

    #[must_use]
    pub(crate) fn markdown(mut self, markdown: Option<String>) -> Self {
        if let Some(section) = markdown
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
        {
            self.sections.push(section);
        }
        self.last_is_inline = false;
        self
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }

    fn add_inline(mut self, text: String) -> Self {
        if text.is_empty() {
            return self;
        }
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self
    }
}

#[must_use]
pub(crate) fn to_markdown(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_children(el, &mut out);
    let trimmed = LINE_END_SPACE
        .as_ref()
        .map_or_else(|| out.clone(), |re| re.replace_all(&out, "").into_owned());
    let trimmed = strip_line_start_spaces(&trimmed);
    let trimmed = collapse_inner_space(&trimmed);
    let trimmed = BLANK_LINES.as_ref().map_or_else(
        || trimmed.clone(),
        |re| re.replace_all(&trimmed, "\n\n").into_owned(),
    );
    escape_backticks(trimmed.trim())
}

fn strip_line_start_spaces(raw: &str) -> String {
    raw.split('\n')
        .map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            let keep_indent =
                trimmed.starts_with("- ") || trimmed.starts_with(|c: char| c.is_ascii_digit());
            if keep_indent { line } else { trimmed }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn collapse_inner_space(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.split('\n') {
        if !out.is_empty() {
            out.push('\n');
        }
        let mut chars = line.chars().peekable();
        while let Some(character) = chars.next() {
            if character == ' ' || character == '\t' {
                let mut run = 1;
                while chars.peek() == Some(&character) {
                    chars.next();
                    run += 1;
                }
                let after_text = out.chars().next_back().is_some_and(|c| !c.is_whitespace());
                if run >= 2 && after_text {
                    out.push(' ');
                } else {
                    for _ in 0..run {
                        out.push(character);
                    }
                }
            } else {
                out.push(character);
            }
        }
    }
    out
}

fn append_children(parent: ElementRef<'_>, out: &mut String) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => push_text(out, &text.text),
            Node::Element(element) => match element.name() {
                "br" => out.push('\n'),
                "b" | "strong" | "i" | "em" | "a" => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_children(element, out);
                    }
                }
                "ul" | "ol" => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_list(element, out);
                    }
                }
                name if BLOCK.contains(&name) => {
                    out.push_str("\n\n");
                    if let Some(element) = ElementRef::wrap(child) {
                        append_children(element, out);
                    }
                    out.push_str("\n\n");
                }
                _ => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_children(element, out);
                    }
                }
            },
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

const BLOCK: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "blockquote",
    "figure",
    "aside",
    "nav",
    "table",
    "details",
    "fieldset",
    "form",
];

fn append_list(list: ElementRef<'_>, out: &mut String) {
    out.push_str("\n\n");
    let ordered = list.value().name() == "ol";
    let mut index = 0;
    for item in list.children().filter_map(ElementRef::wrap) {
        if item.value().name() != "li" {
            append_children(item, out);
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut text = String::new();
        append_children(item, &mut text);
        let text = text
            .trim()
            .replace('\n', &format!("\n{}", " ".repeat(marker.len())));
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn push_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_text(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn escape_text(raw: &str) -> String {
    INLINE.as_ref().map_or_else(
        || raw.to_owned(),
        |re| re.replace_all(raw, "\\$0").into_owned(),
    )
}
