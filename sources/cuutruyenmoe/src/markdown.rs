use scraper::{ElementRef, Node};

const INLINE_CHARS: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

pub(crate) fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_line(line.trim_start_matches([' ', '\t']), &mut out);
    }
    escape_backticks(&out)
}

fn escape_line(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let digits = chars
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    let list_marker = (1..=9).contains(&digits)
        && matches!(chars.get(digits), Some('.' | ')'))
        && chars
            .get(digits + 1)
            .is_none_or(|character| character.is_whitespace());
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
    let spaced = |offset: usize| {
        chars
            .get(offset)
            .is_none_or(|character| character.is_whitespace())
    };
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
        '~' => chars.get(1) == Some(&'~') && chars.get(2) == Some(&'~'),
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

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "blockquote"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "hr"
            | "li"
            | "tr"
            | "table"
    )
}

fn normalize_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if ch.is_whitespace()
            || matches!(
                ch,
                '\u{00a0}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}'
            )
        {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn append_children(
    out: &mut String,
    parent: ElementRef<'_>,
    bold: bool,
    skip_first_heading_p: bool,
) {
    let mut skipped = false;
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => {
                let norm = normalize_ws(&text.text);
                if !norm.is_empty() {
                    out.push_str(&escape_markdown(&norm));
                }
            }
            Node::Element(el) => {
                if skip_first_heading_p
                    && !skipped
                    && el.name() == "p"
                    && el.classes().any(|class| class == "font-semibold")
                {
                    skipped = true;
                    continue;
                }
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(out, element, bold);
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

fn append_element(out: &mut String, element: ElementRef<'_>, bold: bool) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => {
            let marker = if bold { "" } else { "**" };
            let mut inner = String::new();
            append_children(&mut inner, element, true, false);
            let trimmed = inner.trim();
            if !trimmed.is_empty() {
                out.push_str(marker);
                out.push_str(trimmed);
                out.push_str(marker);
            }
        }
        "i" | "em" => {
            let mut inner = String::new();
            append_children(&mut inner, element, bold, false);
            let trimmed = inner.trim();
            if !trimmed.is_empty() {
                out.push('*');
                out.push_str(trimmed);
                out.push('*');
            }
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            let marker = if bold { "" } else { "**" };
            let mut inner = String::new();
            append_children(&mut inner, element, true, false);
            let trimmed = inner.trim();
            if !trimmed.is_empty() {
                out.push_str(marker);
                out.push_str(trimmed);
                out.push_str(marker);
            }
            out.push_str("\n\n");
        }
        _ if is_block(name) => {
            out.push_str("\n\n");
            append_children(out, element, bold, false);
            out.push_str("\n\n");
        }
        _ => append_children(out, element, bold, false),
    }
}

pub(crate) fn element_to_markdown(element: ElementRef<'_>, skip_first_heading_p: bool) -> String {
    let mut raw = String::new();
    append_children(&mut raw, element, false, skip_first_heading_p);
    let mut lines = Vec::new();
    let mut blank_run = 0;
    for line in raw.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            blank_run = 0;
            lines.push(trimmed.to_owned());
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
    pub(crate) fn description_element(
        &mut self,
        element: Option<ElementRef<'_>>,
        skip_first_heading_p: bool,
    ) {
        let Some(element) = element else {
            return;
        };
        let text = element_to_markdown(element, skip_first_heading_p);
        if !text.trim().is_empty() {
            self.sections.push(text);
            self.last_is_inline = false;
        }
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return;
        };
        let formatted = format!("**{}:** {}", escape_markdown(label), escape_markdown(value));
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&formatted);
            }
        } else {
            self.sections.push(formatted);
        }
        self.last_is_inline = true;
    }

    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}
