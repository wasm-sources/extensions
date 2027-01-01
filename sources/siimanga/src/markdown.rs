use std::collections::HashSet;
use std::sync::LazyLock;

use ego_tree::NodeRef;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

static BLOCK_MARKER: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:\s|$)|[-+](?:\s|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
});
static ORDERED_MARKER: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t]|$)"));
static EXTRA_NEWLINES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"\n{3,}"));
static INNER_SPACES: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(\S)[ \t]{2,}"));
static LIST_MARKER: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^(?:- |[0-9]+\. )"));

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn normalize_text(text: &str) -> String {
    text.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn escape_syntax(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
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

fn escape(text: &str) -> String {
    escape_backticks(&escape_syntax(text))
}

fn rating_text(rating: f64, max: i32, votes: i32) -> String {
    let raw = (rating * 10.0 / f64::from(max) - 0.5).ceil();
    let halves = (0..=10).take_while(|value| f64::from(*value) < raw).count();
    let stars = format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    );
    format!("{stars} {} ({votes})", round_rating(rating))
}

fn round_rating(rating: f64) -> String {
    let decimal = rating.to_string();
    decimal.split_once('.').map_or_else(
        || decimal.clone(),
        |(whole, fraction)| {
            let mut digits = fraction.bytes().chain(std::iter::repeat(b'0'));
            let cents =
                (digits.next().unwrap_or(b'0') - b'0') * 10 + digits.next().unwrap_or(b'0') - b'0';
            let cents = cents + u8::from(digits.next().unwrap_or(b'0') >= b'5');
            if cents == 100 {
                let integer = whole.parse::<i128>().unwrap_or_default();
                return (integer + if whole.starts_with('-') { -1 } else { 1 }).to_string();
            }
            if cents == 0 {
                return if whole == "-0" {
                    "0".to_owned()
                } else {
                    whole.to_owned()
                };
            }
            format!("{whole}.{cents:02}")
                .trim_end_matches('0')
                .to_owned()
        },
    )
}

#[derive(Default)]
pub(crate) struct Builder {
    sections: Vec<String>,
}

impl Builder {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, max: i32, votes: i32) {
        let Some(value) = value.filter(|rating| rating.is_finite()) else {
            return;
        };
        self.add(Some(rating_text(value, max, votes)));
    }

    pub(crate) fn description_html(&mut self, html: Option<&str>, base: &Url) {
        self.add(html.and_then(|value| html_to_markdown(value, base)));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty() && seen.insert(*title))
            .map(|title| format!("- {}", escape(title)))
            .collect();
        if !items.is_empty() {
            self.add(Some(format!(
                "**Alternative Names:**\n{}",
                items.join("\n")
            )));
        }
    }

    pub(crate) fn build(self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}

pub(crate) fn html_to_markdown(html: &str, base: &Url) -> Option<String> {
    let doc = Html::parse_document(&format!("<html><body>{html}</body></html>"));
    let body = doc.select(&Selector::parse("body").ok()?).next()?;
    let text = render(body, base);
    (!text.is_empty()).then_some(text)
}

fn render(element: ElementRef<'_>, base: &Url) -> String {
    let raw = children(element, base, false);
    let lines = raw
        .split('\n')
        .map(|line| {
            let line = line.trim_end_matches([' ', '\t']);
            let trimmed = line.trim_start_matches([' ', '\t']);
            if LIST_MARKER
                .as_ref()
                .is_ok_and(|regex| regex.is_match(trimmed))
            {
                line
            } else {
                trimmed
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let lines = INNER_SPACES.as_ref().map_or_else(
        |_| lines.clone(),
        |re| re.replace_all(&lines, "$1 ").into_owned(),
    );
    let lines = EXTRA_NEWLINES.as_ref().map_or_else(
        |_| lines.clone(),
        |re| re.replace_all(&lines, "\n\n").into_owned(),
    );
    escape_backticks(lines.trim())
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
        let normalized = normalize_text(&text.text);
        if text.text.starts_with(is_html_space) {
            out.push(' ');
        }
        out.push_str(&escape_syntax(&normalized));
        if !normalized.is_empty() && text.text.ends_with(is_html_space) {
            out.push(' ');
        }
        return;
    }
    let Some(element) = ElementRef::wrap(node) else {
        return;
    };
    match element.value().name() {
        "br" => out.push('\n'),
        "img" | "script" | "style" => {}
        "b" | "strong" => append_inline(out, element, base, true, if bold { "" } else { "**" }),
        "i" | "em" => append_inline(out, element, base, bold, "*"),
        "a" => append_inline(out, element, base, bold, ""),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_inline(out, element, base, true, if bold { "" } else { "**" });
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

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "caption"
            | "col"
            | "colgroup"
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
            | "frame"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "legend"
            | "li"
            | "link"
            | "main"
            | "menu"
            | "meta"
            | "nav"
            | "noframes"
            | "noscript"
            | "ol"
            | "option"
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
            | "title"
            | "tr"
            | "ul"
    )
}

fn append_inline(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool, marker: &str) {
    let content = children(element, base, bold);
    let text = content.trim();
    if text.is_empty() {
        out.push_str(&content);
        return;
    }
    let before = out.chars().last();
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    let punctuation = |ch: char| !ch.is_alphanumeric() && !ch.is_whitespace();
    let after = element.next_sibling().and_then(|node| match node.value() {
        Node::Text(text) => text.text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(before.is_some_and(char::is_alphanumeric) && text.starts_with(punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric) && text.ends_with(punctuation));
    let link = (element.value().name() == "a")
        .then(|| abs_url(base, element, "href"))
        .filter(|url| url.starts_with("http") && !text.contains('\n'));
    if let Some(url) = link {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        let url = encode_markdown_url(&url);
        out.push('[');
        out.push_str(text);
        out.push_str("](");
        out.push_str(&url);
        out.push(')');
    } else if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), |url| url.to_string()),
        _ => String::new(),
    }
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn append_list(out: &mut String, element: ElementRef<'_>, base: &Url, bold: bool) {
    out.push_str("\n\n");
    for node in element
        .children()
        .filter(|node| ElementRef::wrap(*node).is_none_or(|el| el.value().name() != "li"))
    {
        append(out, node, base, bold);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://siikomik.com").expect("base url")
    }

    #[test]
    fn escapes_markdown_syntax_and_paired_backticks() {
        assert_eq!(escape("  *hello* `a` `b`"), r"\*hello\* \`a\` \`b`");
        assert_eq!(escape("hello `world"), "hello `world");
        assert_eq!(escape("1. item\n# heading"), "1\\. item\n\\# heading");
    }

    #[test]
    fn formats_ratings_with_half_stars_and_two_decimals() {
        assert_eq!(rating_text(4.63, 5, 80), "★★★★✬ 4.63 (80)");
        assert_eq!(rating_text(5.0, 5, 1), "★★★★★ 5 (1)");
        assert_eq!(rating_text(0.0, 5, 1), "☆☆☆☆☆ 0 (1)");
        assert_eq!(round_rating(4.0), "4");
        assert_eq!(round_rating(4.5), "4.5");
        assert_eq!(round_rating(4.245), "4.25");
    }

    #[test]
    fn builds_a_description_from_an_html_synopsis_and_alt_titles() {
        let mut builder = Builder::default();
        builder.rating(Some(4.63), 5, 80);
        builder.description_html(Some("<p>First line.</p><p>Second line.</p>"), &base());
        builder.alt_titles(&[" Alt One ".to_owned(), "Alt Two".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some(
                "★★★★✬ 4.63 (80)\n\nFirst line.\n\nSecond line.\n\n**Alternative Names:**\n- Alt One\n- Alt Two"
            )
        );
    }

    #[test]
    fn converts_inline_markup_to_markdown() {
        assert_eq!(
            html_to_markdown("A <b>bold</b> word and <a href=\"/x\">a link</a>.", &base())
                .as_deref(),
            Some("A **bold** word and [a link](https://siikomik.com/x).")
        );
    }
}
