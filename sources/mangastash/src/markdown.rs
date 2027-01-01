use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Node};

static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static LINE_END_SPACE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)[ \t]+$").ok());
static BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

#[must_use]
pub(crate) fn escape_markdown(raw: &str) -> String {
    let dedented = INDENT
        .as_ref()
        .map_or_else(|| raw.to_owned(), |re| re.replace_all(raw, "").into_owned());
    let inlined = INLINE.as_ref().map_or_else(
        || dedented.clone(),
        |re| re.replace_all(&dedented, "\\$0").into_owned(),
    );
    escape_backticks(&inlined)
}

fn escape_backticks(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    for (index, character) in chars.iter().enumerate() {
        if *character == '`'
            && chars
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*character);
    }
    out
}

#[must_use]
pub(crate) fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "half stars are counted as whole numbers"
    )]
    let halves = ((rating * 10.0 / max - 0.5).ceil() as i64).clamp(0, 10);
    let mut out = String::new();
    out.push_str(&"★".repeat(usize::try_from(halves / 2).unwrap_or(0)));
    out.push_str(&"✬".repeat(usize::try_from(halves % 2).unwrap_or(0)));
    out.push_str(&"☆".repeat(usize::try_from(5 - (halves + 1) / 2).unwrap_or(0)));
    out
}

#[must_use]
pub(crate) fn markdown_number(value: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the rating is rounded to two decimals before it is scaled"
    )]
    let scaled = (value * 100.0).round() as i64;
    let whole = scaled / 100;
    let fraction = scaled % 100;
    if fraction == 0 {
        whole.to_string()
    } else if fraction % 10 == 0 {
        format!("{whole}.{}", fraction / 10)
    } else {
        format!("{whole}.{fraction:02}")
    }
}

#[derive(Default)]
pub(crate) struct DescriptionBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl DescriptionBuilder {
    #[must_use]
    pub(crate) fn rating(mut self, rating: Option<f64>, max: f64, votes: Option<i64>) -> Self {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return self;
        };
        let mut text = format!("{} {}", rating_stars(value, max), markdown_number(value));
        if let Some(votes) = votes {
            let _formatted = write!(text, " ({votes})");
        }
        self.sections.push(text);
        self.last_is_inline = false;
        self.last_is_rating = true;
        self
    }

    #[must_use]
    pub(crate) fn info(self, facts: &[String]) -> Self {
        self.add_inline(
            facts
                .iter()
                .map(|fact| escape_markdown(fact.trim()))
                .filter(|fact| !fact.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
        )
    }

    #[must_use]
    pub(crate) fn markdown(mut self, markdown: Option<String>) -> Self {
        if let Some(section) = markdown
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
        {
            self.sections.push(section);
        }
        self.last_is_inline = false;
        self.last_is_rating = false;
        self
    }

    #[must_use]
    pub(crate) fn alt_titles(self, titles: &[String]) -> Self {
        let mut seen: Vec<String> = Vec::new();
        for title in titles {
            let title = title.trim().to_owned();
            if !title.is_empty() && !seen.contains(&title) {
                seen.push(title);
            }
        }
        if seen.is_empty() {
            return self;
        }
        let items: Vec<String> = seen.iter().map(|title| escape_markdown(title)).collect();
        let list = items
            .iter()
            .map(|item| format!("- {item}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.markdown(Some(format!("**Alternative Names:**\n{list}")))
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }

    fn add_inline(mut self, text: String) -> Self {
        if text.is_empty() {
            return self;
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
        self
    }
}

#[must_use]
pub(crate) fn to_markdown(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_children(el, &mut out);
    let trimmed = LINE_END_SPACE
        .as_ref()
        .map_or_else(|| out.clone(), |re| re.replace_all(&out, "").into_owned());
    let trimmed = strip_line_start_spaces(&trimmed);
    let trimmed = collapse_inner_space(&trimmed);
    let trimmed = BLANK_LINES.as_ref().map_or_else(
        || trimmed.clone(),
        |re| re.replace_all(&trimmed, "\n\n").into_owned(),
    );
    escape_backticks(trimmed.trim())
}

fn strip_line_start_spaces(raw: &str) -> String {
    raw.split('\n')
        .map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            let keep_indent =
                trimmed.starts_with("- ") || trimmed.starts_with(|c: char| c.is_ascii_digit());
            if keep_indent { line } else { trimmed }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn collapse_inner_space(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.split('\n') {
        if !out.is_empty() {
            out.push('\n');
        }
        let mut chars = line.chars().peekable();
        while let Some(character) = chars.next() {
            if character == ' ' || character == '\t' {
                let mut run = 1;
                while chars.peek() == Some(&character) {
                    chars.next();
                    run += 1;
                }
                let after_text = out.chars().next_back().is_some_and(|c| !c.is_whitespace());
                if run >= 2 && after_text {
                    out.push(' ');
                } else {
                    for _ in 0..run {
                        out.push(character);
                    }
                }
            } else {
                out.push(character);
            }
        }
    }
    out
}

fn append_children(parent: ElementRef<'_>, out: &mut String) {
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => push_text(out, &text.text),
            Node::Element(element) => match element.name() {
                "br" => out.push('\n'),
                "b" | "strong" | "i" | "em" | "a" => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_children(element, out);
                    }
                }
                "ul" | "ol" => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_list(element, out);
                    }
                }
                name if BLOCK.contains(&name) => {
                    out.push_str("\n\n");
                    if let Some(element) = ElementRef::wrap(child) {
                        append_children(element, out);
                    }
                    out.push_str("\n\n");
                }
                _ => {
                    if let Some(element) = ElementRef::wrap(child) {
                        append_children(element, out);
                    }
                }
            },
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

const BLOCK: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "blockquote",
    "figure",
    "aside",
    "nav",
    "table",
    "details",
    "fieldset",
    "form",
];

fn append_list(list: ElementRef<'_>, out: &mut String) {
    out.push_str("\n\n");
    let ordered = list.value().name() == "ol";
    let mut index = 0;
    for item in list.children().filter_map(ElementRef::wrap) {
        if item.value().name() != "li" {
            append_children(item, out);
            continue;
        }
        let marker = if ordered {
            format!("{}. ", index + 1)
        } else {
            "- ".to_owned()
        };
        index += 1;
        let mut text = String::new();
        append_children(item, &mut text);
        let text = text
            .trim()
            .replace('\n', &format!("\n{}", " ".repeat(marker.len())));
        if !text.is_empty() {
            out.push_str(&marker);
            out.push_str(&text);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn push_text(out: &mut String, text: &str) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_text(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn escape_text(raw: &str) -> String {
    INLINE.as_ref().map_or_else(
        || raw.to_owned(),
        |re| re.replace_all(raw, "\\$0").into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(html: &str) -> scraper::Html {
        scraper::Html::parse_fragment(html)
    }

    #[test]
    fn stars_follow_the_original_rounding() {
        assert_eq!(rating_stars(2.5, 5.0), "★★✬☆☆");
        assert_eq!(rating_stars(5.0, 5.0), "★★★★★");
        assert_eq!(rating_stars(4.8, 10.0), "★★✬☆☆");
        assert_eq!(rating_stars(0.0, 5.0), "☆☆☆☆☆");
    }

    #[test]
    fn numbers_drop_trailing_zeros() {
        assert_eq!(markdown_number(2.5), "2.5");
        assert_eq!(markdown_number(4.0), "4");
        assert_eq!(markdown_number(3.75), "3.75");
        assert_eq!(markdown_number(0.5), "0.5");
    }

    #[test]
    fn builds_the_description_sections() {
        let description = DescriptionBuilder::default()
            .rating(Some(2.5), 5.0, Some(107))
            .info(&[
                "Safe".to_owned(),
                "Ranked #1 in Popularity (30 days)".to_owned(),
            ])
            .markdown(Some("Deemed useless.".to_owned()))
            .alt_titles(&["Romelia Senki".to_owned()])
            .build();
        assert_eq!(
            description.as_deref(),
            Some(
                "★★✬☆☆ 2.5 (107)\nSafe · Ranked #1 in Popularity (30 days)\n\nDeemed useless.\n\n**Alternative Names:**\n- Romelia Senki"
            )
        );
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
        assert_eq!(escape_markdown("   indented"), "indented");
        assert_eq!(escape_markdown("`code` and `"), "\\`code\\` and `");
    }

    #[test]
    fn converts_paragraphs_to_markdown() {
        let doc = fragment("<div><p>One.</p><p>Two<br>lines.</p></div>");
        let selector = scraper::Selector::parse("div").unwrap();
        let el = doc.select(&selector).next().unwrap();
        assert_eq!(to_markdown(el), "One.\n\nTwo\nlines.");
    }

    #[test]
    fn collapses_runs_of_spaces_after_text() {
        assert_eq!(collapse_inner_space("a  b\t\tc"), "a b c");
        assert_eq!(collapse_inner_space("  leading  stays"), "  leading stays");
    }
}
