use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};
use unicode_general_category::{GeneralCategory, get_general_category};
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

fn escape_markdown_syntax(input: &str) -> String {
    let text = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"$1\$2$3").into_owned(),
    )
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

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{A0}') {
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

fn split_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes.get(index) == Some(&b'\r') {
            out.push(&text[start..index]);
            index += if bytes.get(index + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            start = index;
        } else if bytes.get(index) == Some(&b'\n') {
            out.push(&text[start..index]);
            index += 1;
            start = index;
        } else {
            index += 1;
        }
    }
    out.push(&text[start..]);
    out
}

struct Converter<'a> {
    base: &'a Url,
    keep_newlines: bool,
}

impl Converter<'_> {
    fn element(&self, element: ElementRef<'_>) -> String {
        let mut raw = String::new();
        self.children(&mut raw, element, false);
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

    fn children(&self, out: &mut String, parent: ElementRef<'_>, bold: bool) {
        for child in parent.children() {
            match child.value() {
                Node::Text(text) => self.text(out, &text.text),
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child) {
                        self.node(out, element, bold);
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

    fn text(&self, out: &mut String, text: &str) {
        if !self.keep_newlines {
            append_markdown_text(out, &normalise_whitespace(text));
            return;
        }
        for (index, line) in split_lines(text).into_iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            append_markdown_text(out, &normalise_whitespace(line));
        }
    }

    fn node(&self, out: &mut String, element: ElementRef<'_>, bold: bool) {
        match element.value().name() {
            "br" => out.push('\n'),
            "b" | "strong" => {
                let marker = if bold { "" } else { "**" };
                self.emphasis(out, element, marker, true);
            }
            "i" | "em" => self.emphasis(out, element, "*", bold),
            "a" => self.link(out, element, bold),
            "ul" => self.list(out, element, false, bold),
            "ol" => self.list(out, element, true, bold),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                out.push_str("\n\n");
                let marker = if bold { "" } else { "**" };
                self.emphasis(out, element, marker, true);
                out.push_str("\n\n");
            }
            tag if is_block_tag(tag) => {
                out.push_str("\n\n");
                self.children(out, element, bold);
                out.push_str("\n\n");
            }
            _ => self.children(out, element, bold),
        }
    }

    fn emphasis(&self, out: &mut String, element: ElementRef<'_>, marker: &str, bold: bool) {
        let mut content = String::new();
        self.children(&mut content, element, bold);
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
        let previous = out.chars().last();
        let first = text.chars().next();
        let last = text.chars().last();
        let opens =
            !(previous.is_some_and(is_letter_or_digit) && first.is_some_and(is_punctuation));
        let closes = !(after.is_some_and(is_letter_or_digit) && last.is_some_and(is_punctuation));
        if !text.contains('\n') && opens && closes {
            out.push_str(marker);
            out.push_str(text);
            out.push_str(marker);
        } else {
            out.push_str(text);
        }
        out.push_str(&content[trail_start..]);
    }

    fn link(&self, out: &mut String, link: ElementRef<'_>, bold: bool) {
        let mut content = String::new();
        self.children(&mut content, link, bold);
        let text = content.trim();
        if text.is_empty() {
            out.push_str(&content);
            return;
        }
        let lead_len = content.len() - content.trim_start().len();
        let trail_start = content.trim_end().len();
        out.push_str(&content[..lead_len]);
        let absolute = link
            .attr("href")
            .map(str::trim)
            .filter(|href| !href.is_empty())
            .and_then(|href| jsoup_abs_url(self.base, href))
            .unwrap_or_default();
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
        out.push_str(&content[trail_start..]);
    }

    fn list(&self, out: &mut String, list: ElementRef<'_>, ordered: bool, bold: bool) {
        out.push_str("\n\n");
        for child in list.children() {
            let is_item = matches!(child.value(), Node::Element(element) if element.name() == "li");
            if is_item {
                continue;
            }
            match child.value() {
                Node::Text(text) => append_markdown_text(out, &normalise_whitespace(&text.text)),
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child) {
                        self.node(out, element, bold);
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
            self.children(&mut item_text, item, bold);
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

fn normalize_markdown_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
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

fn is_letter_or_digit(ch: char) -> bool {
    matches!(
        get_general_category(ch),
        GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter
            | GeneralCategory::DecimalNumber
    )
}

fn is_punctuation(ch: char) -> bool {
    !is_letter_or_digit(ch) && !ch.is_whitespace()
}

fn has_empty_path(href: &str) -> bool {
    let Some((_, rest)) = href.split_once("://") else {
        return false;
    };
    rest.find(['/', '?', '#'])
        .is_none_or(|end| rest.as_bytes().get(end) != Some(&b'/'))
}

fn jsoup_abs_url(base: &Url, href: &str) -> Option<String> {
    let joined = base.join(href).ok()?;
    if !has_empty_path(href) || joined.path() != "/" {
        return Some(joined.to_string());
    }
    let mut out = String::from(&joined[..url::Position::BeforePath]);
    if let Some(query) = joined.query() {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = joined.fragment() {
        out.push('#');
        out.push_str(fragment);
    }
    Some(out)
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

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
    }

    pub(crate) fn description_html(
        &mut self,
        element: Option<ElementRef<'_>>,
        base: &Url,
        keep_newlines: bool,
    ) {
        let converter = Converter {
            base,
            keep_newlines,
        };
        self.add(element.map(|element| converter.element(element)));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .filter(|title| !title.trim().is_empty())
            .collect();
        if items.is_empty() {
            return;
        }
        let mut section = format!("**{}:**", escape_markdown(label));
        for item in items {
            section.push_str("\n- ");
            section.push_str(&item);
        }
        self.add(Some(section));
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

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    fn markdown_of(html: &str, keep_newlines: bool) -> String {
        let fragment = Html::parse_fragment(html);
        let base = Url::parse("https://manhuaplus.top").unwrap();
        let element = fragment.root_element();
        let converter = Converter {
            base: &base,
            keep_newlines,
        };
        converter.element(element)
    }

    #[test]
    fn converts_inline_markup_and_links() {
        assert_eq!(markdown_of("<p><strong>Hi</strong></p>", false), "**Hi**");
        assert_eq!(
            markdown_of(r#"<p>See <a href="/x">this</a></p>"#, false),
            "See [this](https://manhuaplus.top/x)"
        );
    }

    #[test]
    fn keeps_paragraph_line_breaks_only_when_asked() {
        assert_eq!(markdown_of("<p>a<br>b</p>", false), "a\nb");
        assert_eq!(markdown_of("<p>a\nb</p>", true), "a\nb");
        assert_eq!(markdown_of("<p>a\nb</p>", false), "a b");
    }

    #[test]
    fn builds_alternative_names_after_the_description() {
        let mut description = Description::default();
        description.alt_titles(
            &[
                "One".to_owned(),
                " Two ".to_owned(),
                "One".to_owned(),
                String::new(),
            ],
            "Alternative Names",
        );
        assert_eq!(
            description.build().as_deref(),
            Some("**Alternative Names:**\n- One\n- Two")
        );
    }
}
