use scraper::{ElementRef, Node};

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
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
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "html",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

fn is_block(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

#[must_use]
pub(crate) fn to_markdown(root: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_children(root, false, &mut out);
    let mut lines = Vec::new();
    for line in out.split('\n') {
        lines.push(strip_line_start(line));
    }
    let joined = lines.join("\n");
    let collapsed = collapse_inner_space(&joined);
    let blanks = collapse_blank_lines(&collapsed);
    escape_backticks(blanks.trim())
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let deindented: String = text
        .split('\n')
        .map(strip_indent)
        .collect::<Vec<_>>()
        .join("\n");
    let inline = escape_inline(&deindented);
    let blocks = inline
        .split('\n')
        .map(escape_block_start)
        .collect::<Vec<_>>()
        .join("\n");
    escape_backticks(&blocks)
}

fn strip_indent(line: &str) -> &str {
    line.trim_start_matches([' ', '\t'])
}

fn strip_line_start(line: &str) -> String {
    let stripped = strip_indent(line);
    if stripped.starts_with("- ") || is_numbered_list(stripped) {
        line.to_owned()
    } else {
        stripped.to_owned()
    }
}

fn is_numbered_list(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return false;
    }
    line[digits..].starts_with(". ")
}

fn collapse_inner_space(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(&character) = characters.get(index) {
        if !matches!(character, ' ' | '\t') {
            out.push(character);
            index += 1;
            continue;
        }
        let start = index;
        while matches!(characters.get(index), Some(' ' | '\t')) {
            index += 1;
        }
        let run = index - start;
        let after_word = start
            .checked_sub(1)
            .and_then(|before| characters.get(before))
            .is_some_and(|ch| !ch.is_whitespace());
        if run >= 2 && after_word {
            out.push(' ');
        } else {
            out.extend(characters.iter().take(index).skip(start));
        }
    }
    out
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0_usize;
    for character in text.chars() {
        if character == '\n' {
            newlines += 1;
            if newlines > 2 {
                continue;
            }
        } else {
            newlines = 0;
        }
        out.push(character);
    }
    out
}

fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn escape_block_start(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) && follows_space(&line[hashes..]) {
        return format!("\\{line}");
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '+')
        && follows_space(&line[1..])
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    let mut characters = line.chars();
    if let Some(first) = characters.next()
        && matches!(first, '-' | '=' | ':' | '|' | '~')
        && characters.all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(delimiter) = rest.chars().next()
            && matches!(delimiter, '.' | ')')
            && follows_space(&rest[1..])
        {
            return format!("{}\\{rest}", &line[..digits]);
        }
    }
    line.to_owned()
}

fn follows_space(rest: &str) -> bool {
    rest.chars().next().is_none_or(char::is_whitespace)
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('`') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        if after.contains('`') {
            out.push('\\');
        }
        out.push('`');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn append_children(parent: ElementRef<'_>, bold: bool, out: &mut String) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_text(&text.text, out),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(element, bold, out);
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

fn append_element(element: ElementRef<'_>, bold: bool, out: &mut String) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(element, if bold { "" } else { "**" }, true, out),
        "i" | "em" => append_emphasis(element, "*", bold, out),
        "a" => append_link(element, bold, out),
        "ul" | "ol" => append_list(element, name == "ol", bold, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(element, if bold { "" } else { "**" }, true, out);
            out.push_str("\n\n");
        }
        block if is_block(block) => {
            out.push_str("\n\n");
            append_children(element, bold, out);
            out.push_str("\n\n");
        }
        _ => append_children(element, bold, out),
    }
}

fn append_text(text: &str, out: &mut String) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_inline(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn append_emphasis(element: ElementRef<'_>, marker: &str, bold: bool, out: &mut String) {
    let mut content = String::new();
    append_children(element, bold, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(content_prefix(&content));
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
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(content_suffix(&content));
}

fn append_link(element: ElementRef<'_>, bold: bool, out: &mut String) {
    let mut content = String::new();
    append_children(element, bold, &mut content);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(content_prefix(&content));
    let url = element.attr("href").unwrap_or("");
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
        out.push_str(&encode_markdown_url(url));
        out.push(')');
    }
    out.push_str(content_suffix(&content));
}

fn append_list(element: ElementRef<'_>, ordered: bool, bold: bool, out: &mut String) {
    out.push_str("\n\n");
    for child in element.children() {
        let name = child.value().as_element().map(scraper::node::Element::name);
        if name == Some("li") {
            continue;
        }
        match child.value() {
            Node::Text(text) => append_text(&text.text, out),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(element, bold, out);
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
    for (index, item) in element
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "li")
        .enumerate()
    {
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let mut content = String::new();
        append_children(item, bold, &mut content);
        let indent = format!("\n{}", " ".repeat(marker.len()));
        let text = content.trim().lines().collect::<Vec<_>>().join(&indent);
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn content_prefix(content: &str) -> &str {
    &content[..content.len() - content.trim_start().len()]
}

fn content_suffix(content: &str) -> &str {
    &content[content.trim_end().len()..]
}

fn is_punctuation(character: char) -> bool {
    !character.is_alphanumeric() && !character.is_whitespace()
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn markdown(html: &str, selector: &str) -> String {
        let doc = Html::parse_fragment(html);
        let selector = scraper::Selector::parse(selector).unwrap();
        let element = doc.select(&selector).next().unwrap();
        to_markdown(element)
    }

    #[test]
    fn paragraphs_become_plain_text() {
        assert_eq!(
            markdown(
                "<div><p>For Paula, not a single day passed by.</p></div>",
                "div"
            ),
            "For Paula, not a single day passed by."
        );
    }

    #[test]
    fn round_brackets_and_bold_survive() {
        assert_eq!(
            markdown("<div><p>A <b>bold</b> word (x)</p></div>", "div"),
            "A **bold** word (x)"
        );
    }

    #[test]
    fn markdown_specials_are_escaped() {
        assert_eq!(escape_markdown("*star* [link]"), "\\*star\\* \\[link\\]");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("- item"), "\\- item");
    }
}
