use std::collections::HashSet;
use std::sync::LazyLock;

use ego_tree::NodeRef;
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
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());
static EXTRA_NEWLINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());
static INNER_SPACES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\S)(?:[ \t]{2,})").ok());
static TRAILING_SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)[ \t]+$").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
    let indented = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    let inline = MARKDOWN_INLINE.as_ref().map_or_else(
        || indented.clone(),
        |regex| regex.replace_all(&indented, r"\$0").into_owned(),
    );
    let blocked = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || inline.clone(),
        |regex| regex.replace_all(&inline, r"\$0").into_owned(),
    );
    let ordered = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || blocked.clone(),
        |regex| regex.replace_all(&blocked, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&ordered)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (index, character) in input.char_indices() {
        if character == '`'
            && bytes
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push_str("\n- ");
        out.push_str(line);
    }
    Some(out)
}

fn text_cleanup(raw: &str) -> String {
    let stripped = TRAILING_SPACES.as_ref().map_or_else(
        || raw.to_owned(),
        |regex| regex.replace_all(raw, "").into_owned(),
    );
    let stripped = strip_line_starts(&stripped);
    let stripped = INNER_SPACES.as_ref().map_or_else(
        || stripped.clone(),
        |regex| regex.replace_all(&stripped, "$1 ").into_owned(),
    );
    EXTRA_NEWLINES.as_ref().map_or_else(
        || stripped.clone(),
        |regex| regex.replace_all(&stripped, "\n\n").into_owned(),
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

fn children(element: ElementRef<'_>, base: &Url, bold: bool) -> String {
    let mut out = String::new();
    for node in element.children() {
        append(&mut out, node, base, bold);
    }
    out
}

fn append(out: &mut String, node: NodeRef<'_, Node>, base: &Url, bold: bool) {
    if let Node::Text(text) = node.value() {
        if is_raw_text(node.parent()) {
            return;
        }
        append_flat_text(out, &text.text);
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    match element.value().name() {
        "br" => out.push('\n'),
        "img" | "script" | "style" => {}
        "b" | "strong" => append_emphasis(out, element, base, bold, if bold { "" } else { "**" }),
        "i" | "em" => append_emphasis(out, element, base, bold, "*"),
        "a" => append_link(out, element, base, bold),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(out, element, base, bold, if bold { "" } else { "**" });
            out.push_str("\n\n");
        }
        "ul" | "ol" => append_list(out, element, base, bold),
        tag => {
            let delimiter = if is_block(tag) { "\n\n" } else { "" };
            out.push_str(delimiter);
            out.push_str(&children(element, base, bold));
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
    out.push_str(&escape_markdown(&normalise(trimmed)));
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

fn is_html_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn append_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    base: &Url,
    bold: bool,
    marker: &str,
) {
    let content = children(element, base, bold);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let before = out.chars().last();
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let punctuation = |character: char| !character.is_alphanumeric() && !character.is_whitespace();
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

fn append_link(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool) {
    let content = children(element, base, bold);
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

fn append_list(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool) {
    out.push_str("\n\n");
    for node in element
        .children()
        .filter(|node| ElementRef::wrap(*node).is_none_or(|child| child.value().name() != "li"))
    {
        append(out, node, base, bold);
        out.push_str("\n\n");
    }
    for (index, item) in element
        .child_elements()
        .filter(|child| child.value().name() == "li")
        .enumerate()
    {
        let marker = if element.value().name() == "ol" {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        let content = children(item, base, bold);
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

pub(crate) fn to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let raw = children(element, base, false);
    let trimmed = text_cleanup(&raw);
    escape_backticks(trimmed.trim()).trim().to_owned()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before cast"
)]
fn rating_stars(rating: f64, max: i32) -> String {
    let halves = (rating * 10.0 / f64::from(max) - 0.5)
        .ceil()
        .clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5usize.saturating_sub(halves.div_ceil(2)))
    )
}

fn format_rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        if self.last_is_rating {
            if let Some(last) = self.sections.last_mut() {
                last.push('\n');
                last.push_str(&text);
            }
        } else if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, max: i32, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let mut text = format!(
            "{} {}",
            rating_stars(value, max),
            format_rating_number(value)
        );
        if let Some(votes) = votes {
            text.push_str(" (");
            text.push_str(&votes.to_string());
            text.push(')');
        }
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(formatted);
    }

    pub(crate) fn description(&mut self, element: Option<ElementRef<'_>>, base: &Url) {
        self.add(element.map(|element| to_markdown(element, base)));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list("Alternative Names", &items));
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
    use scraper::{Html, Selector};

    use super::*;

    fn markdown(html: &str) -> String {
        let doc = Html::parse_fragment(html);
        let selector = Selector::parse("div").expect("selector");
        let element = doc.select(&selector).next().expect("div");
        let base = Url::parse("https://www.niadd.com").expect("base");
        to_markdown(element, &base)
    }

    #[test]
    fn blocks_are_separated_and_markdown_is_escaped() {
        let html = "<div><p>a *b*</p><p># heading</p></div>";
        assert_eq!(markdown(html), "a \\*b\\*\n\n\\# heading");
    }

    #[test]
    fn line_breaks_carry_over() {
        assert_eq!(markdown("<div>one<br />two</div>"), "one\ntwo");
    }

    #[test]
    fn ratings_and_alt_titles_share_the_builder() {
        let mut description = MarkdownDescription::default();
        description.rating(Some(5.0), 5, Some(1364));
        description.field("Released", Some("2018"));
        description.alt_titles(&["MP".to_owned()]);
        assert_eq!(
            description.build().as_deref(),
            Some("★★★★★ 5 (1364)\n**Released:** 2018\n\n**Alternative Names:**\n- MP")
        );
    }

    #[test]
    fn half_stars_follow_the_max() {
        assert_eq!(rating_stars(4.1, 5), "★★★★☆");
        assert_eq!(rating_stars(5.0, 5), "★★★★★");
    }

    #[test]
    fn paired_backticks_only_are_escaped() {
        assert_eq!(escape_markdown("a `b` c `"), "a \\`b\\` c `");
    }
}
