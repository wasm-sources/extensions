use std::fmt::Write as _;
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

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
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
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, max: f64, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let mut text = format!("{} {}", rating_stars(value, max), rating_number(value));
        if let Some(votes) = votes {
            let _formatted = write!(text, " ({votes})");
        }
        self.add(Some(text));
    }

    pub(crate) fn description_html(&mut self, element: Option<ElementRef<'_>>, base: &Url) {
        self.add(element.map(|element| element_to_markdown(element, base)));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join(
                "

",
            ))
        }
    }
}

fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0);
    let mut out = String::with_capacity(5);
    for position in 0..5_u32 {
        let full = f64::from(position * 2 + 2);
        let half = f64::from(position * 2 + 1);
        if halves >= full {
            out.push('\u{2605}');
        } else if (halves - half).abs() < f64::EPSILON {
            out.push('\u{272c}');
        } else {
            out.push('\u{2606}');
        }
    }
    out
}

fn rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(crate) fn element_to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let mut raw = String::new();
    append_markdown_children(&mut raw, element, false, base);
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

fn append_markdown_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_syntax(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn append_markdown_children(out: &mut String, parent: ElementRef<'_>, bold: bool, base: &Url) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => append_markdown_text(out, &normalise_whitespace(&text.text)),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_markdown_element(out, element, bold, base);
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

fn append_markdown_element(out: &mut String, element: ElementRef<'_>, bold: bool, base: &Url) {
    let tag = element.value().name();
    match tag {
        "br" => out.push('\n'),
        "b" | "strong" => {
            let marker = if bold { "" } else { "**" };
            append_markdown_emphasis(out, element, marker, true, base);
        }
        "i" | "em" => append_markdown_emphasis(out, element, "*", bold, base),
        "a" => append_markdown_link(out, element, bold, base),
        "ul" | "ol" => append_markdown_list(out, element, tag == "ol", bold, base),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            let marker = if bold { "" } else { "**" };
            append_markdown_emphasis(out, element, marker, true, base);
            out.push_str("\n\n");
        }
        _ if is_block_tag(tag) => {
            out.push_str("\n\n");
            append_markdown_children(out, element, bold, base);
            out.push_str("\n\n");
        }
        _ => append_markdown_children(out, element, bold, base),
    }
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

fn append_markdown_emphasis(
    out: &mut String,
    element: ElementRef<'_>,
    marker: &str,
    bold: bool,
    base: &Url,
) {
    let mut content = String::new();
    append_markdown_children(&mut content, element, bold, base);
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
    let opens = !(prev.is_some_and(is_letter_or_digit) && first.is_some_and(is_punctuation));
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

fn append_markdown_link(out: &mut String, link: ElementRef<'_>, bold: bool, base: &Url) {
    let mut content = String::new();
    append_markdown_children(&mut content, link, bold, base);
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
        .and_then(|href| jsoup_abs_url(base, href))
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

fn append_markdown_list(
    out: &mut String,
    list: ElementRef<'_>,
    ordered: bool,
    bold: bool,
    base: &Url,
) {
    out.push_str("\n\n");
    for child in list.children() {
        let is_item = matches!(child.value(), Node::Element(element) if element.name() == "li");
        if !is_item {
            match child.value() {
                Node::Text(text) => append_markdown_text(out, &normalise_whitespace(&text.text)),
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_markdown_element(out, element, bold, base);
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
        append_markdown_children(&mut item_text, item, bold, base);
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

    fn markdown_of(html: &str) -> String {
        let fragment = Html::parse_fragment(html);
        let base = Url::parse("https://ungtycomics.net").unwrap();
        element_to_markdown(fragment.root_element(), &base)
    }

    #[test]
    fn formats_bold_paragraphs_and_links() {
        assert_eq!(markdown_of("<p><strong>Hello</strong></p>"), "**Hello**");
        assert_eq!(
            markdown_of("<p>See <a href=\"/x\">this</a></p>"),
            "See [this](https://ungtycomics.net/x)"
        );
    }

    #[test]
    fn drops_images_and_keeps_line_breaks() {
        assert_eq!(markdown_of("<p>a<br>b</p>"), "a\nb");
        assert_eq!(markdown_of("<p><img src=\"/x.jpg\"></p>"), "");
    }

    #[test]
    fn keeps_host_only_links_without_a_trailing_slash() {
        assert_eq!(
            markdown_of("<p><a href=\"http://kareemahmed.artstation.com\">site</a></p>"),
            "[site](http://kareemahmed.artstation.com)"
        );
        assert_eq!(
            markdown_of("<p><a href=\"http://x.com\">site</a></p>"),
            "[site](http://x.com)"
        );
    }

    #[test]
    fn ratings_render_as_stars_and_votes() {
        let mut builder = MarkdownDescription::default();
        builder.rating(Some(4.8), 5.0, Some(491));
        assert_eq!(builder.build().as_deref(), Some("★★★★★ 4.8 (491)"));
        let mut builder = MarkdownDescription::default();
        builder.rating(Some(3.0), 5.0, None);
        assert_eq!(builder.build().as_deref(), Some("★★★☆☆ 3"));
        let mut builder = MarkdownDescription::default();
        builder.rating(None, 5.0, Some(1));
        assert_eq!(builder.build(), None);
    }

    #[test]
    fn collapses_nbsp_and_keeps_bold_after_a_combining_mark() {
        assert_eq!(markdown_of("<p>a\u{A0} b</p>"), "a b");
        assert_eq!(
            markdown_of("<p><strong>x\u{64B}</strong><strong>!</strong></p>"),
            "**x\u{64B}****!**"
        );
    }
}
