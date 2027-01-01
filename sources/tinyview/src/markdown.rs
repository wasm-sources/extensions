use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

use crate::BLOCK_TAGS;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_LINE_END_SPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)[ \t]+$").ok());
static MARKDOWN_INNER_SPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\S)[ \t]{2,}").ok());
static MARKDOWN_LINE_BREAKS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());
static MARKDOWN_BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

pub(crate) fn render(html: &str, base: &Url) -> Option<String> {
    let doc = Html::parse_document(html);
    let body_sel = Selector::parse("body").ok()?;
    let body = doc.select(&body_sel).next()?;
    let mut out = String::new();
    append_children(body, false, base, &mut out);
    Some(post_process(&out))
}

fn post_process(raw: &str) -> String {
    let mut text = raw.to_owned();
    if let Some(re) = MARKDOWN_LINE_END_SPACE.as_ref() {
        text = re.replace_all(&text, "").into_owned();
    }
    text = strip_line_start_space(&text);
    if let Some(re) = MARKDOWN_INNER_SPACE.as_ref() {
        text = re.replace_all(&text, "$1 ").into_owned();
    }
    if let Some(re) = MARKDOWN_BLANK_LINES.as_ref() {
        text = re.replace_all(&text, "\n\n").into_owned();
    }
    escape_markdown_backticks(text.trim())
}

fn strip_line_start_space(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let rest = line.trim_start_matches([' ', '\t']);
            let keep = rest.starts_with("- ") || starts_with_list_number(rest);
            if keep { line } else { rest }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn starts_with_list_number(text: &str) -> bool {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return false;
    }
    let rest = &text[digits..];
    let mut chars = rest.chars();
    matches!(chars.next(), Some('.' | ')'))
        && chars.next().is_none_or(|next| next == ' ' || next == '\t')
}

fn escape_markdown_backticks(text: &str) -> String {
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

pub(crate) fn escape_markdown_syntax(text: &str) -> String {
    let deindented = MARKDOWN_INDENT.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "").into_owned(),
    );
    let escaped = MARKDOWN_INLINE.as_ref().map_or_else(
        || deindented.clone(),
        |re| re.replace_all(&deindented, "\\$0").into_owned(),
    );
    escape_block_lines(&escaped)
}

fn escape_block_lines(text: &str) -> String {
    text.split('\n')
        .map(escape_block_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_block_line(line: &str) -> String {
    if let Some(rest) = line.strip_prefix('>') {
        return format!("\\>{rest}");
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes)
        && line
            .chars()
            .nth(hashes)
            .is_none_or(|next| next == ' ' || next == '\t')
    {
        return format!("\\{line}");
    }
    if line.starts_with('-') || line.starts_with('+') {
        let rest = &line[1..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            return format!("\\{line}");
        }
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if is_setext_line(line) {
        return format!("\\{line}");
    }
    escape_list_number(line)
}

fn is_setext_line(line: &str) -> bool {
    let mut chars = line.chars();
    match chars.next() {
        Some('-' | '=' | ':' | '|' | '~') => {}
        _ => return false,
    }
    chars.all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
}

fn escape_list_number(line: &str) -> String {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return line.to_owned();
    }
    let rest = &line[digits..];
    let mut chars = rest.chars();
    if !matches!(chars.next(), Some('.' | ')')) {
        return line.to_owned();
    }
    let after = chars.next();
    if after.is_some_and(|next| next != ' ' && next != '\t') {
        return line.to_owned();
    }
    let marker = digits;
    format!("{}\\{rest}", &line[..marker])
}

fn append_children(parent: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    for node in parent.children() {
        append_node(node, bold, base, out);
    }
}

fn append_node(
    node: ego_tree::NodeRef<'_, scraper::Node>,
    bold: bool,
    base: &Url,
    out: &mut String,
) {
    match node.value() {
        Node::Text(text) => append_text(&normalise(&text.text), out),
        Node::Element(_) => {
            let Some(element) = ElementRef::wrap(node) else {
                return;
            };
            match element.value().name() {
                "br" => out.push('\n'),
                "b" | "strong" => {
                    let marker = if bold { "" } else { "**" };
                    append_emphasis(element, marker, true, base, out);
                }
                "i" | "em" => append_emphasis(element, "*", bold, base, out),
                "a" => append_link(element, bold, base, out),
                "ul" | "ol" => append_list(element, bold, base, out),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    out.push_str("\n\n");
                    let marker = if bold { "" } else { "**" };
                    append_emphasis(element, marker, true, base, out);
                    out.push_str("\n\n");
                }
                name => {
                    if BLOCK_TAGS.contains(&name) {
                        out.push_str("\n\n");
                        append_children(element, bold, base, out);
                        out.push_str("\n\n");
                    } else {
                        append_children(element, bold, base, out);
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

fn normalise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{a0}') {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(character);
        }
    }
    out
}

fn append_text(text: &str, out: &mut String) {
    let starts_with_space = text.starts_with(' ');
    let ends_with_space = text.chars().count() > 1 && text.ends_with(' ');
    if starts_with_space {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if ends_with_space {
        out.push(' ');
    }
}

fn append_emphasis(
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: &Url,
    out: &mut String,
) {
    let content = render_children(element, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let after = next_text_character(element);
    let opens = !(out.chars().last().is_some_and(is_alphanumeric)
        && text.chars().next().is_some_and(is_punctuation));
    let closes =
        !(after.is_some_and(is_alphanumeric) && text.chars().last().is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn next_text_character(element: ElementRef<'_>) -> Option<char> {
    element.next_siblings().find_map(|node| match node.value() {
        Node::Text(text) => Some(normalise(&text.text)).and_then(|text| text.chars().next()),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    })
}

fn is_alphanumeric(character: char) -> bool {
    character.is_alphanumeric()
}

fn is_punctuation(character: char) -> bool {
    !character.is_alphanumeric() && !character.is_whitespace()
}

fn append_link(element: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    let content = render_children(element, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let url = abs_url(base, element, "href");
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_url(&url));
        out.push(')');
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_list(element: ElementRef<'_>, bold: bool, base: &Url, out: &mut String) {
    out.push_str("\n\n");
    for node in element.children() {
        let is_item = node
            .value()
            .as_element()
            .is_some_and(|inner| inner.name() == "li");
        if !is_item {
            append_node(node, bold, base, out);
            out.push_str("\n\n");
        }
    }
    let ordered = element.value().name() == "ol";
    for (index, item) in element.children().filter_map(ElementRef::wrap).enumerate() {
        if item.value().name() != "li" {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let text = render_children(item, bold, base).trim().to_owned();
        let text = MARKDOWN_LINE_BREAKS.as_ref().map_or_else(
            || text.clone(),
            |re| {
                re.replace_all(&text, format!("\n{}", " ".repeat(marker.len())))
                    .into_owned()
            },
        );
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn render_children(element: ElementRef<'_>, bold: bool, base: &Url) -> String {
    let mut out = String::new();
    append_children(element, bold, base, &mut out);
    out
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn encode_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://example.com").expect("valid test base url")
    }

    #[test]
    fn plain_text_passes_through() {
        assert_eq!(
            render("Follow your fave pals - Dave & Happiness.", &base()).as_deref(),
            Some("Follow your fave pals - Dave & Happiness.")
        );
    }

    #[test]
    fn paragraphs_and_breaks_become_newlines() {
        assert_eq!(
            render("<p>One</p><p>Two</p>Three<br>Four", &base()).as_deref(),
            Some("One\n\nTwo\n\nThree\nFour")
        );
    }

    #[test]
    fn block_markers_in_text_are_escaped() {
        assert_eq!(
            escape_markdown_syntax("# not a heading"),
            "\\# not a heading"
        );
        assert_eq!(escape_markdown_syntax("1. not a list"), "1\\. not a list");
        assert_eq!(escape_markdown_syntax("a *star*"), "a \\*star\\*");
    }

    #[test]
    fn links_are_markdownified() {
        assert_eq!(
            render("<a href=\"https://e.com/a b\">Site</a>", &base()).as_deref(),
            Some("[Site](https://e.com/a%20b)")
        );
    }
}
