use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

use crate::html::{abs_url, is_actually_whitespace, is_java_whitespace, normalise_whitespace};

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());
static MARKDOWN_BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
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

pub(crate) fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

const BLOCK_TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "frameset",
    "script",
    "noscript",
    "style",
    "meta",
    "link",
    "title",
    "frame",
    "noframes",
    "section",
    "nav",
    "aside",
    "hgroup",
    "header",
    "footer",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "pre",
    "div",
    "blockquote",
    "hr",
    "address",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "ins",
    "del",
    "s",
    "dl",
    "dt",
    "dd",
    "li",
    "table",
    "caption",
    "th",
    "td",
    "tr",
    "thead",
    "tbody",
    "tfoot",
    "col",
    "colgroup",
    "menu",
    "details",
    "summary",
    "main",
    "article",
    "center",
    "dir",
    "output",
    "progress",
    "video",
    "audio",
    "canvas",
    "math",
    "svg",
];

fn is_block(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

pub(crate) fn element_to_markdown(el: ElementRef<'_>, base: &Url) -> String {
    let mut out = String::new();
    append_children(&mut out, el, false, base);
    post_process(&out)
}

fn post_process(raw: &str) -> String {
    let without_trailing = strip_line_end_space(raw);
    let without_indent = strip_line_start_space(&without_trailing);
    let collapsed = collapse_inner_space(&without_indent);
    let blank_lines = MARKDOWN_BLANK_LINES.as_ref().map_or_else(
        || collapsed.clone(),
        |re| re.replace_all(&collapsed, "\n\n").into_owned(),
    );
    escape_backticks(trim_space(&blank_lines))
}

fn trim_space(text: &str) -> &str {
    text.trim_matches(is_java_whitespace)
}

fn strip_line_end_space(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_end_matches([' ', '\t']);
        out.push_str(trimmed);
    }
    out
}

fn strip_line_start_space(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let stripped = line.trim_start_matches([' ', '\t']);
        let listed = stripped.starts_with("- ") || is_ordered_marker(stripped);
        if line.len() != stripped.len() && listed {
            let indent = &line[..line.len() - stripped.len()];
            out.push_str(indent);
        }
        out.push_str(stripped);
    }
    out
}

fn is_ordered_marker(text: &str) -> bool {
    let digits: usize = text.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return false;
    }
    text[digits..].starts_with(". ")
}

fn collapse_inner_space(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut run = false;
    let mut previous_non_space = false;
    for ch in raw.chars() {
        if ch == ' ' || ch == '\t' {
            if previous_non_space {
                run = true;
            } else {
                out.push(ch);
            }
        } else {
            if run {
                out.push(' ');
                run = false;
            }
            out.push(ch);
            previous_non_space = !is_actually_whitespace(ch) && ch != '\n';
            if ch == '\n' {
                previous_non_space = false;
            }
        }
    }
    if run {
        out.push(' ');
    }
    out
}

fn append_children(out: &mut String, el: ElementRef<'_>, bold: bool, base: &Url) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => {
                let normalised = normalise_whitespace(text.text.as_ref());
                append_text(out, &normalised);
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    append_element(out, child_el, bold, base);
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

fn append_element(out: &mut String, el: ElementRef<'_>, bold: bool, base: &Url) {
    match el.value().name() {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(out, el, "**", bold, base),
        "i" | "em" => append_emphasis(out, el, "*", bold, base),
        "a" => append_link(out, el, bold, base),
        "ul" => append_list(out, el, false, bold, base),
        "ol" => append_list(out, el, true, bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(out, el, if bold { "" } else { "**" }, true, base);
            out.push_str("\n\n");
        }
        name => {
            if is_block(name) {
                out.push_str("\n\n");
                append_children(out, el, bold, base);
                out.push_str("\n\n");
            } else {
                append_children(out, el, bold, base);
            }
        }
    }
}

fn append_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(trim_spaces(text)));
    if text.chars().count() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn trim_spaces(text: &str) -> &str {
    text.trim_matches(' ')
}

fn leading_whitespace(text: &str) -> &str {
    &text[..text.len() - text.trim_start_matches(is_java_whitespace).len()]
}

fn trailing_whitespace(text: &str) -> &str {
    &text[text.trim_end_matches(is_java_whitespace).len()..]
}

fn append_emphasis(out: &mut String, el: ElementRef<'_>, marker: &str, bold: bool, base: &Url) {
    let mut content = String::new();
    append_children(&mut content, el, bold, base);
    let text = trim_space(&content);
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(leading_whitespace(&content));
    let next_char = el.next_sibling().and_then(|sibling| match sibling.value() {
        Node::Text(node) => normalise_whitespace(node.text.as_ref()).chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(out.chars().next_back().is_some_and(char::is_alphanumeric)
        && text.chars().next().is_some_and(is_punctuation));
    let closes = !(next_char.is_some_and(char::is_alphanumeric)
        && text.chars().next_back().is_some_and(is_punctuation));
    if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(trailing_whitespace(&content));
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !is_java_whitespace(ch)
}

fn append_link(out: &mut String, el: ElementRef<'_>, bold: bool, base: &Url) {
    let mut content = String::new();
    append_children(&mut content, el, bold, base);
    let text = trim_space(&content);
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    out.push_str(leading_whitespace(&content));
    let url = abs_url(base, el, "href");
    if !url.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&url));
        out.push(')');
    }
    out.push_str(trailing_whitespace(&content));
}

fn append_list(out: &mut String, el: ElementRef<'_>, ordered: bool, bold: bool, base: &Url) {
    out.push_str("\n\n");
    for child in el.children() {
        let is_item = matches!(child.value(), Node::Element(element) if element.name() == "li");
        if is_item {
            continue;
        }
        match child.value() {
            Node::Text(text) => {
                let normalised = normalise_whitespace(text.text.as_ref());
                append_text(out, &normalised);
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    append_element(out, child_el, bold, base);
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
    let mut index = 0usize;
    for child in el.children() {
        let Node::Element(element) = child.value() else {
            continue;
        };
        if element.name() != "li" {
            continue;
        }
        let Some(item) = scraper::ElementRef::wrap(child) else {
            continue;
        };
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut text = String::new();
        append_children(&mut text, item, bold, base);
        let text = trim_space(&text).replace('\n', &format!("\n{}", " ".repeat(marker.len())));
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
    }

    pub(crate) fn description(&mut self, element: Option<ElementRef<'_>>, base: &Url) {
        self.add(element.map(|el| element_to_markdown(el, base)));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[&str]) {
        let mut seen: Vec<&str> = Vec::new();
        let mut items: Vec<String> = Vec::new();
        for title in titles {
            let trimmed = title.trim();
            if trimmed.is_empty() || seen.contains(&trimmed) {
                continue;
            }
            seen.push(trimmed);
            items.push(escape_markdown(trimmed));
        }
        self.add(markdown_list("Alternative Names", &items));
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let lines: Vec<String> = items.iter().map(|item| format!("- {item}")).collect();
    Some(format!(
        "**{}:**\n{}",
        escape_markdown(label),
        lines.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn convert(html: &str) -> String {
        let doc = Html::parse_document(html);
        let base = Url::parse("https://example.com/").unwrap();
        element_to_markdown(doc.root_element(), &base)
    }

    #[test]
    fn paragraphs_and_links_become_markdown() {
        assert_eq!(
            convert(
                "<div><p>&nbsp;</p><p><a href=\"https://a.test/x?_rdt_sid=1&amp;_rdt_idx=2\">Link raw</a></p><p>Hello</p></div>"
            ),
            "[Link raw](https://a.test/x?_rdt_sid=1&_rdt_idx=2)\n\nHello"
        );
    }

    #[test]
    fn nested_emphasis_inside_a_link() {
        assert_eq!(
            convert("<p><a href=\"https://t.test/a/\"><strong><em>LINK</em></strong></a></p>"),
            "[***LINK***](https://t.test/a/)"
        );
    }

    #[test]
    fn lines_keep_their_markdown_lists() {
        assert_eq!(convert("<ul><li>one</li><li>two</li></ul>"), "- one\n- two");
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(convert("<p>a *b* [c]</p>"), r"a \*b\* \[c\]");
    }
}
