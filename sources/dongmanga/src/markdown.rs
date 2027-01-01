use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());
static MARKDOWN_INNER_SPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\S)[ \t]{2,}").ok());
static MARKDOWN_LINE_BREAKS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());
static MARKDOWN_BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

pub(crate) fn to_markdown(
    element: ElementRef<'_>,
    base: Option<&Url>,
    keep_newlines: bool,
) -> String {
    let mut raw = String::new();
    append_markdown_children(&mut raw, element, false, keep_newlines, base);
    let cleaned = normalize_markdown_lines(&raw);
    let cleaned = MARKDOWN_INNER_SPACE.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "$1 ").into_owned(),
    );
    let cleaned = MARKDOWN_BLANK_LINES.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "\n\n").into_owned(),
    );
    escape_backticks(cleaned.trim())
}

fn escape_markdown_syntax(input: &str) -> String {
    let s = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let s = MARKDOWN_INLINE
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    let s = MARKDOWN_BLOCK_START
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || s.clone(),
        |re| re.replace_all(&s, r"$1\$2$3").into_owned(),
    )
}

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (idx, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(idx + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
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

fn normalize_markdown_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed_end = line.trim_end_matches([' ', '\t']);
        let rest = trimmed_end.trim_start_matches([' ', '\t']);
        if keep_indent(rest) {
            out.push_str(trimmed_end);
        } else {
            out.push_str(rest);
        }
    }
    out
}

fn keep_indent(after_spaces: &str) -> bool {
    if after_spaces.starts_with("- ") {
        return true;
    }
    let digits = after_spaces.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && after_spaces[digits..].starts_with(". ")
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(ch);
            last_was_space = false;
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

fn append_markdown_children(
    out: &mut String,
    parent: ElementRef<'_>,
    bold: bool,
    keep_newlines: bool,
    base: Option<&Url>,
) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_markdown_text_node(out, &text.text, keep_newlines),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_markdown_element(out, element, bold, keep_newlines, base);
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

fn append_markdown_text_node(out: &mut String, text: &str, keep_newlines: bool) {
    if keep_newlines {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        for (idx, line) in normalized.split('\n').enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            append_markdown_text(out, &normalise_whitespace(line));
        }
    } else {
        append_markdown_text(out, &normalise_whitespace(text));
    }
}

fn append_markdown_element(
    out: &mut String,
    element: ElementRef<'_>,
    bold: bool,
    keep_newlines: bool,
    base: Option<&Url>,
) {
    let tag = element.value().name();
    match tag {
        "br" => out.push('\n'),
        "b" | "strong" => {
            let marker = if bold { "" } else { "**" };
            append_markdown_emphasis(out, element, marker, true, keep_newlines, base);
        }
        "i" | "em" => {
            append_markdown_emphasis(out, element, "*", bold, keep_newlines, base);
        }
        "a" => append_markdown_link(out, element, bold, keep_newlines, base),
        "ul" | "ol" => {
            append_markdown_list(out, element, tag == "ol", bold, keep_newlines, base);
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            let marker = if bold { "" } else { "**" };
            append_markdown_emphasis(out, element, marker, true, keep_newlines, base);
            out.push_str("\n\n");
        }
        _ if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_markdown_children(out, element, bold, keep_newlines, base);
            out.push_str("\n\n");
        }
        _ => append_markdown_children(out, element, bold, keep_newlines, base),
    }
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn append_markdown_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    keep_newlines: bool,
    base: Option<&Url>,
) {
    let mut content = String::new();
    append_markdown_children(&mut content, element, bold, keep_newlines, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead_len = content.len() - content.trim_start().len();
    let trail_start = content.trim_end().len();
    out.push_str(&content[..lead_len]);
    let after = element
        .next_sibling()
        .and_then(|sibling| match sibling.value() {
            Node::Text(text) => normalise_whitespace(&text.text).chars().next(),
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
    let opens = !(prev.is_some_and(char::is_alphanumeric) && first.is_some_and(is_punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric) && last.is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[trail_start..]);
}

fn append_markdown_link(
    out: &mut String,
    link: ElementRef<'_>,
    bold: bool,
    keep_newlines: bool,
    base: Option<&Url>,
) {
    let mut content = String::new();
    append_markdown_children(&mut content, link, bold, keep_newlines, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead_len = content.len() - content.trim_start().len();
    let trail_start = content.trim_end().len();
    out.push_str(&content[..lead_len]);
    let abs: String = link
        .attr("href")
        .map(str::trim)
        .filter(|href| !href.is_empty())
        .and_then(|href| match base {
            Some(base_url) => base_url.join(href).ok().map(String::from),
            None => Url::parse(href).ok().map(String::from),
        })
        .unwrap_or_default();
    if !abs.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&abs));
        out.push(')');
    }
    out.push_str(&content[trail_start..]);
}

fn append_markdown_list(
    out: &mut String,
    list: ElementRef<'_>,
    ordered: bool,
    bold: bool,
    keep_newlines: bool,
    base: Option<&Url>,
) {
    out.push_str("\n\n");
    for child in list.children() {
        let is_item = matches!(child.value(), Node::Element(element) if element.name() == "li");
        if !is_item {
            match child.value() {
                Node::Text(text) => append_markdown_text_node(out, &text.text, keep_newlines),
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_markdown_element(out, element, bold, keep_newlines, base);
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
    }
    let mut index = 0usize;
    for child in list.children() {
        let Some(item) = ElementRef::wrap(child) else {
            continue;
        };
        if item.value().name() != "li" {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut item_text = String::new();
        append_markdown_children(&mut item_text, item, bold, keep_newlines, base);
        let trimmed = item_text.trim();
        let replacement = format!("\n{}", " ".repeat(marker.len()));
        let text = MARKDOWN_LINE_BREAKS.as_ref().map_or_else(
            || trimmed.to_owned(),
            |re| re.replace_all(trimmed, replacement.as_str()).into_owned(),
        );
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "li"
            | "table"
            | "caption"
            | "thead"
            | "tfoot"
            | "tbody"
            | "colgroup"
            | "col"
            | "tr"
            | "th"
            | "td"
            | "video"
            | "audio"
            | "canvas"
            | "details"
            | "menu"
            | "plaintext"
            | "template"
            | "article"
            | "main"
            | "svg"
            | "math"
            | "center"
            | "dir"
            | "isindex"
            | "listing"
            | "xmp"
            | "marquee"
            | "dialog"
    )
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    fn markdown(html: &str) -> String {
        let document = Html::parse_fragment(html);
        let base = Url::parse("https://example.com/").ok();
        to_markdown(document.root_element(), base.as_ref(), false)
    }

    #[test]
    fn formats_inline_and_block_elements() {
        assert_eq!(
            markdown("<p>Hello <strong>world</strong>!</p><p><a href=\"/post/1\">Link</a></p>"),
            "Hello **world**!\n\n[Link](https://example.com/post/1)"
        );
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(markdown("<p>2 * 3 = 6 [x]</p>"), "2 \\* 3 = 6 \\[x\\]");
    }
}

pub(crate) fn alt_title_list(titles: &[String]) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut items = Vec::new();
    for title in titles {
        let title = title.trim();
        if title.is_empty() || seen.iter().any(|seen| seen == title) {
            continue;
        }
        seen.push(title.to_owned());
        items.push(format!("- {}", escape_markdown(title)));
    }
    if items.is_empty() {
        return None;
    }
    Some(format!(
        "**Alternative Names:**
{}",
        items.join(
            "
"
        )
    ))
}

#[cfg(test)]
mod alt_tests {
    use super::*;

    #[test]
    fn lists_alternative_names_once() {
        let titles = vec!["First".to_owned(), " First ".to_owned()];
        assert_eq!(
            alt_title_list(&titles).as_deref(),
            Some(
                "**Alternative Names:**
- First"
            )
        );
        assert_eq!(alt_title_list(&[]), None);
    }
}
