use std::sync::LazyLock;

use ego_tree::NodeRef;
use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

static BLOCK_MARKER: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:\s|$)|[-+](?:\s|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
});
static ORDERED_MARKER: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t]|$)"));
static EXTRA_NEWLINES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"\n{3,}"));
static INNER_SPACES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(\S)(?:[ \t]{2,})"));
static INDENT: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+"));
static TRAILING_SPACES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?m)[ \t]+$"));

fn escape_syntax(text: &str) -> String {
    let indented = INDENT.as_ref().map_or_else(
        |_| text.to_owned(),
        |re| re.replace_all(text, "").into_owned(),
    );
    let mut escaped = String::new();
    for ch in indented.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    if let Ok(marker) = BLOCK_MARKER.as_ref() {
        escaped = marker.replace_all(&escaped, r"\$0").into_owned();
    }
    if let Ok(marker) = ORDERED_MARKER.as_ref() {
        escaped = marker.replace_all(&escaped, r"${1}\${2}${3}").into_owned();
    }
    escaped
}

fn escape_backticks(text: &str) -> String {
    let mut remaining = text.matches('`').count();
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '`' {
            remaining -= 1;
            if remaining > 0 {
                escaped.push('\\');
            }
        }
        escaped.push(ch);
    }
    escaped
}

pub(crate) fn description(
    element: Option<ElementRef<'_>>,
    base: &Url,
    keep_newlines: bool,
) -> Option<String> {
    element
        .map(|element| render(element, base, keep_newlines))
        .filter(|text| !text.is_empty())
}

fn render(element: ElementRef<'_>, base: &Url, keep_newlines: bool) -> String {
    let raw = children(element, base, false, keep_newlines);
    let trimmed = text_cleanup(&raw);
    escape_backticks(trimmed.trim())
}

fn text_cleanup(raw: &str) -> String {
    let stripped = TRAILING_SPACES.as_ref().map_or_else(
        |_| raw.to_owned(),
        |re| re.replace_all(raw, "").into_owned(),
    );
    let stripped = strip_line_starts(&stripped);
    let stripped = INNER_SPACES.as_ref().map_or_else(
        |_| stripped.clone(),
        |re| re.replace_all(&stripped, "$1 ").into_owned(),
    );
    EXTRA_NEWLINES.as_ref().map_or_else(
        |_| stripped.clone(),
        |re| re.replace_all(&stripped, "\n\n").into_owned(),
    )
}

fn strip_line_starts(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            if is_list_start(trimmed) {
                line
            } else {
                trimmed
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_list_start(line: &str) -> bool {
    if line.starts_with("- ") {
        return true;
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

fn children(element: ElementRef<'_>, base: &Url, bold: bool, keep_newlines: bool) -> String {
    let mut out = String::new();
    for node in element.children() {
        append(&mut out, node, base, bold, keep_newlines);
    }
    out
}

fn append(out: &mut String, node: NodeRef<'_, Node>, base: &Url, bold: bool, keep_newlines: bool) {
    if let Node::Text(text) = node.value() {
        if is_raw_text(node.parent()) {
            return;
        }
        if keep_newlines {
            for (index, line) in text.text.split('\n').enumerate() {
                if index > 0 {
                    out.push('\n');
                }
                append_flat_text(out, line);
            }
        } else {
            append_flat_text(out, &text.text);
        }
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    match element.value().name() {
        "br" => out.push('\n'),
        "img" | "script" | "style" => {}
        "b" | "strong" => append_emphasis(
            out,
            element,
            base,
            bold,
            if bold { "" } else { "**" },
            keep_newlines,
        ),
        "i" | "em" => append_emphasis(out, element, base, bold, "*", keep_newlines),
        "a" => append_link(out, element, base, bold, keep_newlines),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(
                out,
                element,
                base,
                bold,
                if bold { "" } else { "**" },
                keep_newlines,
            );
            out.push_str("\n\n");
        }
        "ul" | "ol" => append_list(out, element, base, bold, keep_newlines),
        tag => {
            let delimiter = if is_block(tag) { "\n\n" } else { "" };
            out.push_str(delimiter);
            out.push_str(&children(element, base, bold, keep_newlines));
            out.push_str(delimiter);
        }
    }
}

fn is_raw_text(parent: Option<NodeRef<'_, Node>>) -> bool {
    parent
        .and_then(ElementRef::wrap)
        .is_some_and(|element| matches!(element.value().name(), "script" | "style"))
}

fn append_flat_text(out: &mut String, raw: &str) {
    let trimmed = raw.trim_matches([' ', '\t', '\r']);
    let leading = raw.starts_with([' ', '\t']);
    let trailing = raw.ends_with([' ', '\t']) && raw.chars().count() > 1;
    if leading {
        out.push(' ');
    }
    out.push_str(&escape_syntax(&normalise(trimmed)));
    if trailing {
        out.push(' ');
    }
}

fn normalise(text: &str) -> String {
    text.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn append_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    base: &Url,
    bold: bool,
    marker: &str,
    keep_newlines: bool,
) {
    let content = children(element, base, bold, keep_newlines);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let before = out.chars().last();
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let punctuation = |ch: char| !ch.is_alphanumeric() && !ch.is_whitespace();
    let after = element.next_sibling().and_then(|node| match node.value() {
        Node::Text(node) => node.text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(before.is_some_and(char::is_alphanumeric) && text.starts_with(punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric) && text.ends_with(punctuation));
    if !text.contains('\n') && opens && closes && !marker.is_empty() {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_link(
    out: &mut String,
    element: ElementRef<'_>,
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    let content = children(element, base, bold, keep_newlines);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let url = element
        .attr("href")
        .map_or_else(String::new, |href| resolve(base, href));
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        let url = encode_markdown_url(&url);
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&url);
        out.push(')');
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn resolve(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_default(Into::into)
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
    base: &Url,
    bold: bool,
    keep_newlines: bool,
) {
    out.push_str("\n\n");
    for node in element
        .children()
        .filter(|node| ElementRef::wrap(*node).is_none_or(|el| el.value().name() != "li"))
    {
        append(out, node, base, bold, keep_newlines);
        out.push_str("\n\n");
    }
    for (index, item) in element
        .child_elements()
        .filter(|el| el.value().name() == "li")
        .enumerate()
    {
        let marker = if element.value().name() == "ol" {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let content = children(item, base, bold, keep_newlines);
        if !content.trim().is_empty() {
            out.push_str(&marker);
            out.push_str(
                &content
                    .trim()
                    .lines()
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(&format!("\n{}", " ".repeat(marker.len()))),
            );
            out.push('\n');
        }
    }
    out.push('\n');
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "caption"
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
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tfoot"
            | "tr"
            | "ul"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::{Html, Selector};

    fn markdown(html: &str, keep_newlines: bool) -> String {
        let doc = Html::parse_fragment(html);
        let element = doc.select(&Selector::parse("div").unwrap()).next();
        let base = Url::parse("https://daysneo.com").unwrap();
        description(element, &base, keep_newlines).unwrap_or_default()
    }

    #[test]
    fn line_breaks_and_blank_lines_are_kept() {
        let html = "<div>ひとつ<br />\n<br />\n◆<br />\n<br />\nふたつ</div>";
        assert_eq!(markdown(html, true), "ひとつ\n\n◆\n\nふたつ");
        assert_eq!(
            markdown(html, false),
            "ひとつ

◆

ふたつ"
        );
    }

    #[test]
    fn blocks_are_separated_and_markdown_is_escaped() {
        let html = "<div><p>a *b*</p><p># heading</p></div>";
        assert_eq!(markdown(html, false), "a \\*b\\*\n\n\\# heading");
    }

    #[test]
    fn links_lists_and_emphasis_carry_over() {
        let html =
            "<div><b>bold</b> and <a href='/x'>link</a><ul><li>one</li><li>two</li></ul></div>";
        assert_eq!(
            markdown(html, false),
            "**bold** and [link](https://daysneo.com/x)\n\n- one\n- two"
        );
    }

    #[test]
    fn ordered_markers_and_rules_are_escaped() {
        assert_eq!(escape_syntax("1. item"), "1\\. item");
        assert_eq!(escape_syntax("---"), "\\---");
        assert_eq!(escape_syntax("  * star"), "\\* star");
    }

    #[test]
    fn paired_backticks_only_are_escaped() {
        assert_eq!(escape_backticks("a `b` c `"), "a \\`b\\` c `");
    }
}
