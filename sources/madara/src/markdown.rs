use std::fmt::Write;

use scraper::{ElementRef, Node, Selector};

use crate::html::{Document, block};

pub(crate) fn escape(input: &str) -> String {
    let mut out = String::new();
    for line in input.lines() {
        if !out.is_empty() {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let first = line.chars().next().unwrap_or_default();
        let rest = line.get(first.len_utf8()..).unwrap_or_default();
        let heading = line.bytes().take_while(|b| *b == b'#').count();
        let spaced = |value: &str| value.is_empty() || value.starts_with(char::is_whitespace);
        if first == '>'
            || matches!(first, '-' | '+') && spaced(rest)
            || (1..=6).contains(&heading) && spaced(&line[heading..])
            || line.starts_with("~~~")
            || matches!(first, '-' | '=' | ':' | '|' | '~')
                && rest.chars().all(|ch| "-=:|~ \t".contains(ch))
        {
            out.push('\\');
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        for (i, ch) in line.char_indices() {
            if "\\*_[]<".contains(ch)
                || i == digits
                    && (1..=9).contains(&digits)
                    && matches!(ch, '.' | ')')
                    && spaced(&line[i + 1..])
            {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}

fn escape_backticks(input: &str) -> String {
    let mut seen = false;
    let mut result = String::new();
    let last_tick = input.rfind(char::from(96));
    for (index, ch) in input.char_indices() {
        if ch == char::from(96) {
            seen = true;
            if last_tick.is_some_and(|last| index < last) {
                result.push('\\');
            }
        }
        result.push(ch);
    }
    if seen { result } else { input.to_owned() }
}

fn inline_text(input: &str, out: &mut String) {
    let mut space = false;
    let mut normalized = String::new();
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !space {
                normalized.push(' ');
            }
            space = true;
        } else {
            normalized.push(ch);
            space = false;
        }
    }
    if normalized.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape(normalized.trim_matches(' ')));
    if normalized.len() > 1 && normalized.ends_with(' ') {
        out.push(' ');
    }
}

fn inline_element(doc: &Document, el: ElementRef<'_>, bold: bool, out: &mut String) {
    let tag = el.value().name();
    let strong = matches!(
        tag,
        "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    );
    let mut content = String::new();
    append_children(doc, el, bold || strong, &mut content);
    let value = content.trim();
    if value.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let url = (tag == "a")
        .then(|| doc.url(el, "href"))
        .flatten()
        .filter(|url| matches!(url.scheme(), "http" | "https"));
    if let Some(url) = url.filter(|_| !value.contains('\n')) {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        let url = url
            .as_str()
            .replace('(', "%28")
            .replace(')', "%29")
            .replace(char::from(96), "%60");
        let _formatted = write!(out, "[{value}]({url})");
    } else {
        let mark = if strong && !bold {
            "**"
        } else if matches!(tag, "i" | "em") {
            "*"
        } else {
            ""
        };
        let punctuation = |ch: char| !ch.is_alphanumeric() && !ch.is_whitespace();
        let after = el
            .next_sibling()
            .and_then(|node| node.value().as_text()?.text.chars().next());
        let opens = !(out.ends_with(char::is_alphanumeric) && value.starts_with(punctuation));
        let closes = !(after.is_some_and(char::is_alphanumeric) && value.ends_with(punctuation));
        if opens && closes && !value.contains('\n') {
            let _formatted = write!(out, "{mark}{value}{mark}");
        } else {
            out.push_str(value);
        }
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_list(doc: &Document, el: ElementRef<'_>, bold: bool, out: &mut String) {
    out.push_str("\n\n");
    for (index, li) in el
        .child_elements()
        .filter(|child| child.value().name() == "li")
        .enumerate()
    {
        let mut item = String::new();
        append_children(doc, li, bold, &mut item);
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let marker = if el.value().name() == "ol" {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let indent = format!("\n{}", " ".repeat(marker.len()));
        let _formatted = writeln!(
            out,
            "{marker}{}",
            item.lines()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(&indent)
        );
    }
    out.push('\n');
}

fn append_children(doc: &Document, el: ElementRef<'_>, bold: bool, out: &mut String) {
    for node in el.children() {
        match node.value() {
            Node::Text(text) => inline_text(&text.text, out),
            Node::Element(child) => {
                let Some(el) = ElementRef::wrap(node) else {
                    continue;
                };
                let tag = child.name();
                match tag {
                    "br" => out.push('\n'),
                    "img" | "script" | "style" => {}
                    "ol" | "ul" => append_list(doc, el, bold, out),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        out.push_str("\n\n");
                        inline_element(doc, el, bold, out);
                        out.push_str("\n\n");
                    }
                    "a" | "b" | "strong" | "i" | "em" => inline_element(doc, el, bold, out),
                    _ => {
                        if block(tag) {
                            out.push_str("\n\n");
                        }
                        append_children(doc, el, bold, out);
                        if block(tag) {
                            out.push_str("\n\n");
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
}

pub(crate) fn markdown(doc: &Document, el: ElementRef<'_>) -> String {
    let mut output = String::new();
    append_children(doc, el, false, &mut output);
    let mut lines = Vec::new();
    for line in output.trim().lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() && lines.last().is_some_and(String::is_empty) {
            continue;
        }
        let indent = if trimmed.starts_with("- ")
            || trimmed
                .split_once(". ")
                .is_some_and(|(first, _)| first.bytes().all(|b| b.is_ascii_digit()))
        {
            &line[..line.len() - line.trim_start().len()]
        } else {
            ""
        };
        let normalized = trimmed
            .split([' ', '\t'])
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(format!("{indent}{normalized}"));
    }
    escape_backticks(&lines.join("\n"))
}

pub(crate) fn description(
    doc: &Document,
    css: &str,
    alternative: Option<&str>,
    lang: &str,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(el) = doc.first(css)
        && let Ok(selector) = Selector::parse("p")
    {
        let mut paragraphs = el.select(&selector).peekable();
        if paragraphs.peek().is_none() {
            sections.push(markdown(doc, el));
        } else {
            sections.extend(paragraphs.map(|p| markdown(doc, p)));
        }
    }
    if let Some(alt) = alternative.map(str::trim).filter(|alt| !alt.is_empty()) {
        sections.push(alternative_section(alt, lang));
    }
    sections.retain(|section| !section.is_empty());
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

pub(crate) fn alternative_section(alt: &str, lang: &str) -> String {
    let label = match lang {
        "tr" => "Di\u{11f}er Adlar",
        "pt-BR" => "Nomes alternativos",
        _ => "Alternative Names",
    };
    format!("**{label}:**\n- {}", escape_backticks(&escape(alt)))
}
