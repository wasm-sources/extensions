use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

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

fn escape_markdown_syntax(input: &str) -> String {
    let mut value = String::with_capacity(input.len());
    for line in input.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, true),
            None => (line, false),
        };
        let indented_list = body.starts_with("- ") || is_ordered_item(body);
        if indented_list {
            value.push_str(body);
        } else {
            value.push_str(body.trim_start_matches([' ', '\t']));
        }
        if newline {
            value.push('\n');
        }
    }
    let value = MARKDOWN_INLINE.as_ref().map_or_else(
        || value.clone(),
        |re| re.replace_all(&value, r"\$0").into_owned(),
    );
    let value = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || value.clone(),
        |re| re.replace_all(&value, r"\$0").into_owned(),
    );
    MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || value.clone(),
        |re| re.replace_all(&value, r"$1\$2$3").into_owned(),
    )
}

fn is_ordered_item(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (index, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(index + 1..)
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

fn normalise_text_node(text: &str) -> String {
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

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn append_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn append_children(out: &mut String, parent: ElementRef<'_>, bold: bool, base: &Url) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_text(out, &normalise_text_node(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(out, element, bold, base);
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

fn append_element(out: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    match element.value().name() {
        "br" => out.push('\n'),
        "b" | "strong" => {
            let marker = if bold { "" } else { "**" };
            append_emphasis(out, element, marker, true, base);
        }
        "i" | "em" => append_emphasis(out, element, "*", bold, base),
        "a" => append_link(out, element, bold, base),
        "ul" | "ol" => append_list(out, element, element.value().name() == "ol", bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            let marker = if bold { "" } else { "**" };
            append_emphasis(out, element, marker, true, base);
            out.push_str("\n\n");
        }
        tag if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_children(out, element, bold, base);
            out.push_str("\n\n");
        }
        _ => append_children(out, element, bold, base),
    }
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
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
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
    )
}

fn append_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: &Url,
) {
    let mut content = String::new();
    append_children(&mut content, element, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead = content.len() - content.trim_start().len();
    let trail = content.trim_end().len();
    out.push_str(&content[..lead]);
    let after = element
        .next_sibling()
        .and_then(|sibling| match sibling.value() {
            Node::Text(text) => normalise_text_node(&text.text).chars().next(),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        });
    let before = out.chars().last();
    let opens = !(before.is_some_and(char::is_alphanumeric)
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
    out.push_str(&content[trail..]);
}

fn is_punctuation(ch: char) -> bool {
    !ch.is_alphanumeric() && !ch.is_whitespace()
}

fn append_link(out: &mut String, link: ElementRef<'_>, bold: bool, base: &Url) {
    let mut content = String::new();
    append_children(&mut content, link, bold, base);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let lead = content.len() - content.trim_start().len();
    let trail = content.trim_end().len();
    out.push_str(&content[..lead]);
    let absolute = super::html::abs_url(base, link, "href").unwrap_or_default();
    if !absolute.starts_with("http") || text.contains('\n') {
        out.push_str(text);
    } else {
        if out.ends_with('!') {
            out.pop();
            out.push_str("\\!");
        }
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&encode_markdown_url(&absolute));
        out.push(')');
    }
    out.push_str(&content[trail..]);
}

fn append_list(out: &mut String, list: ElementRef<'_>, ordered: bool, bold: bool, base: &Url) {
    out.push_str("\n\n");
    for child in list.children() {
        let is_item = matches!(child.value(), Node::Element(e) if e.name() == "li");
        if is_item {
            continue;
        }
        match child.value() {
            Node::Text(text) => append_text(out, &normalise_text_node(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(out, element, bold, base);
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
    let mut index = 0_usize;
    for item in list.children().filter_map(ElementRef::wrap) {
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
        append_children(&mut item_text, item, bold, base);
        let trimmed = item_text.trim();
        let indent = format!("\n{}", " ".repeat(marker.len()));
        let text = MARKDOWN_LINE_BREAKS.as_ref().map_or_else(
            || trimmed.to_owned(),
            |re| re.replace_all(trimmed, indent.as_str()).into_owned(),
        );
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn trim_line_ends(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(line.trim_end_matches([' ', '\t']));
    }
    out
}

pub(crate) fn element_to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let mut raw = String::new();
    append_children(&mut raw, element, false, base);
    let cleaned = trim_line_ends(&raw);
    let cleaned = MARKDOWN_INNER_SPACE.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "${1} ").into_owned(),
    );
    let cleaned = MARKDOWN_BLANK_LINES.as_ref().map_or_else(
        || cleaned.clone(),
        |re| re.replace_all(&cleaned, "\n\n").into_owned(),
    );
    escape_backticks(cleaned.trim())
}

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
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
    }

    pub(crate) fn description(&mut self, element: Option<ElementRef<'_>>, base: &Url) {
        self.add(element.map(|el| element_to_markdown(el, base)));
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| escape_markdown(value.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        if joined.is_empty() {
            return;
        }
        self.add_inline(Some(format!("**{}:** {joined}", escape_markdown(label))));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    fn markdown(html: &str) -> String {
        let document = Html::parse_fragment(html);
        let base = Url::parse("https://en.thehentai.net/").ok();
        let element = scraper::Selector::parse("*")
            .ok()
            .and_then(|selector| document.select(&selector).next());
        match (element, base) {
            (Some(element), Some(base)) => element_to_markdown(element, &base),
            _ => String::new(),
        }
    }

    #[test]
    fn collapses_whitespace_and_keeps_line_breaks() {
        assert_eq!(markdown("<div>  a  b <br>c  </div>"), "a b\nc");
        assert_eq!(markdown("<div><p>one</p><p>two</p></div>"), "one\n\ntwo");
    }

    #[test]
    fn escapes_markdown_and_builds_fields() {
        assert_eq!(escape_markdown("[tag] *x*"), "\\[tag\\] \\*x\\*");
        let mut builder = Description::default();
        builder.field("Parodies", &["original".to_owned()]);
        builder.field("Pages", &["12".to_owned()]);
        builder.field("Groups", &[" ".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("**Parodies:** original · **Pages:** 12")
        );
    }
}
