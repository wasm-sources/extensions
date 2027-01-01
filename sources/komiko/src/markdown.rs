use std::fmt::Write;

use scraper::{ElementRef, Html, Node};

pub(crate) fn build_description(
    info: &[Option<&str>],
    html_description: Option<&str>,
    original_title: Option<&str>,
) -> Option<String> {
    let mut sections = Vec::new();
    let info_line = info
        .iter()
        .filter_map(|fact| fact.map(str::trim).filter(|s| !s.is_empty()))
        .map(escape_markdown)
        .collect::<Vec<_>>()
        .join(" · ");
    if !info_line.is_empty() {
        sections.push(info_line);
    }
    if let Some(html) = html_description {
        let converted = html_to_markdown(html);
        if !converted.is_empty() {
            sections.push(converted);
        }
    }
    if let Some(title) = original_title.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(format!(
            "**Alternative Names:**\n- {}",
            escape_markdown(title)
        ));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_syntax(input))
}

fn escape_syntax(input: &str) -> String {
    let mut out = String::new();
    for (line_index, line) in input.split('\n').enumerate() {
        if line_index > 0 {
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
    let Some(last_tick) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut result = String::with_capacity(input.len());
    for (index, ch) in input.char_indices() {
        if ch == '`' && index < last_tick {
            result.push('\\');
        }
        result.push(ch);
    }
    result
}

pub(crate) fn html_to_markdown(html: &str) -> String {
    let fragment = Html::parse_fragment(html);
    let mut output = String::new();
    append_children(fragment.root_element(), false, &mut output);
    let mut lines = Vec::new();
    for line in output.trim().lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() && lines.last().is_some_and(String::is_empty) {
            continue;
        }
        let indent = if trimmed.starts_with("- ")
            || trimmed.split_once(". ").is_some_and(|(first, _)| {
                !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit())
            }) {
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

fn append_children(el: ElementRef<'_>, bold: bool, out: &mut String) {
    for node in el.children() {
        match node.value() {
            Node::Text(text) => append_inline_text(&text.text, out),
            Node::Element(_) => {
                if let Some(child) = ElementRef::wrap(node) {
                    append_element(child, bold, out);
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

fn append_element(el: ElementRef<'_>, bold: bool, out: &mut String) {
    let tag = el.value().name();
    match tag {
        "br" => out.push('\n'),
        "img" | "script" | "style" => {}
        "ol" | "ul" => append_list(el, bold, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_inline_element(el, bold, out);
            out.push_str("\n\n");
        }
        "a" | "b" | "strong" | "i" | "em" => append_inline_element(el, bold, out),
        _ => {
            let is_block = is_block_tag(tag);
            if is_block {
                out.push_str("\n\n");
            }
            append_children(el, bold, out);
            if is_block {
                out.push_str("\n\n");
            }
        }
    }
}

fn append_inline_text(input: &str, out: &mut String) {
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
    out.push_str(&escape_syntax(normalized.trim_matches(' ')));
    if normalized.len() > 1 && normalized.ends_with(' ') {
        out.push(' ');
    }
}

fn append_inline_element(el: ElementRef<'_>, bold: bool, out: &mut String) {
    let tag = el.value().name();
    let strong = matches!(
        tag,
        "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    );
    let mut content = String::new();
    append_children(el, bold || strong, &mut content);
    let value = content.trim();
    if value.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    if tag == "a" {
        let href = el
            .attr("href")
            .map(str::trim)
            .filter(|url| url.starts_with("http"));
        if let Some(url) = href.filter(|_| !value.contains('\n')) {
            if out.ends_with('!') {
                out.insert(out.len() - 1, '\\');
            }
            let encoded = url
                .replace(' ', "%20")
                .replace('(', "%28")
                .replace(')', "%29")
                .replace('`', "%60");
            let _formatted = write!(out, "[{value}]({encoded})");
        } else {
            out.push_str(value);
        }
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

fn append_list(el: ElementRef<'_>, bold: bool, out: &mut String) {
    out.push_str("\n\n");
    for child in el.children() {
        match child.value() {
            Node::Text(text) => {
                append_inline_text(&text.text, out);
                out.push_str("\n\n");
            }
            Node::Element(elem) if elem.name() != "li" => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    append_element(child_el, bold, out);
                    out.push_str("\n\n");
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    for (index, li) in el
        .child_elements()
        .filter(|child| child.value().name() == "li")
        .enumerate()
    {
        let mut item = String::new();
        append_children(li, bold, &mut item);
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

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "details"
            | "dialog"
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
            | "li"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_bold_and_line_breaks_to_markdown() {
        let html = "<b>Titre</b>\r<br />\r<br />Paragraphe un.\r<br />Ligne deux.";
        assert_eq!(
            html_to_markdown(html),
            "**Titre**\n\nParagraphe un.\nLigne deux."
        );
    }

    #[test]
    fn builds_full_description_with_info_body_and_alt_title() {
        let desc = build_description(
            &[Some("Seinen"), Some("16 ans et plus")],
            Some("<b>Résumé</b><br /><br />Texte."),
            Some("Original Title"),
        );
        assert_eq!(
            desc.as_deref(),
            Some(
                "Seinen · 16 ans et plus\n\n**Résumé**\n\nTexte.\n\n**Alternative Names:**\n- Original Title"
            )
        );
    }

    #[test]
    fn returns_none_when_all_sections_empty() {
        assert_eq!(build_description(&[None, Some("  ")], None, Some("")), None);
    }
}
