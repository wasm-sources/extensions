use std::collections::HashSet;
use std::fmt::Write;
use std::sync::LazyLock;

use ego_tree::NodeRef;
use regex::Regex;
use scraper::{ElementRef, Node};
use url::Url;

use crate::html::abs_url;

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

fn rating_text(rating: f64, votes: Option<i32>) -> String {
    let halves = (rating * 2.0 - 0.5).ceil();
    let halves = (0..10)
        .take_while(|value| f64::from(*value) < halves)
        .count();
    let stars = format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    );
    let decimal = rating.to_string();
    let rounded = decimal.split_once('.').map_or_else(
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
    );
    votes.map_or_else(
        || format!("{stars} {rounded}"),
        |votes| format!("{stars} {rounded} ({votes})"),
    )
}

pub(crate) fn description(
    plot: Option<ElementRef<'_>>,
    base: &Url,
    rating: Option<f64>,
    votes: Option<i32>,
    view: Option<String>,
    release: Option<String>,
    alternative: Option<String>,
) -> Option<String> {
    let mut sections = Vec::new();
    let rating = rating.filter(|value| value.is_finite());
    if let Some(rating) = rating {
        sections.push(rating_text(rating, votes));
    }
    let plot = plot
        .map(|element| render(element, base))
        .filter(|plot| !plot.is_empty());
    if let Some(plot) = &plot {
        sections.push(plot.clone());
    }
    let fields = [("View", view), ("Release", release)]
        .into_iter()
        .filter_map(|(label, value)| {
            value.map(|value| format!("**{label}:** {}", escape(value.trim())))
        })
        .collect::<Vec<_>>()
        .join(" · ");
    if !fields.is_empty() {
        if let Some(section) = sections
            .last_mut()
            .filter(|_| rating.is_some() && plot.is_none())
        {
            section.push('\n');
            section.push_str(&fields);
        } else {
            sections.push(fields);
        }
    }
    if let Some(alternative) = alternative {
        let mut seen = HashSet::new();
        let titles = alternative
            .split([',', ';', '/'])
            .map(str::trim)
            .filter(|title| !title.is_empty() && seen.insert(*title))
            .map(|title| format!("- {}", escape(title)))
            .collect::<Vec<_>>();
        if !titles.is_empty() {
            sections.push(format!("**Alternative Names:**\n{}", titles.join("\n")));
        }
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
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
        let normalized = crate::html::normalize_text(&text.text);
        if text.starts_with(crate::html::is_html_space) {
            out.push(' ');
        }
        out.push_str(&escape_syntax(&normalized));
        if !normalized.is_empty() && text.ends_with(crate::html::is_html_space) {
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
            let delimiter = if crate::html::is_block(tag) {
                "\n\n"
            } else {
                ""
            };
            out.push_str(delimiter);
            out.push_str(&children(element, base, bold));
            out.push_str(delimiter);
        }
    }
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
        Node::Text(text) => text.chars().next(),
        Node::Document
        | Node::Fragment
        | Node::Doctype(_)
        | Node::Comment(_)
        | Node::Element(_)
        | Node::ProcessingInstruction(_) => None,
    });
    let opens = !(before.is_some_and(char::is_alphanumeric) && text.starts_with(punctuation));
    let closes = !(after.is_some_and(char::is_alphanumeric) && text.ends_with(punctuation));
    let link = (element.value().name() == "a").then(|| abs_url(base, element, "href"));
    if let Some(url) = link.filter(|url| url.starts_with("http") && !text.contains('\n')) {
        if out.ends_with('!') {
            out.insert(out.len() - 1, '\\');
        }
        let url = url
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('`', "%60");
        let _formatted = write!(out, "[{text}]({url})");
    } else if !text.contains('\n') && opens && closes {
        out.push_str(marker);
        out.push_str(text);
        out.push_str(marker);
    } else {
        out.push_str(text);
    }
    out.push_str(&content[content.trim_end().len()..]);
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
    use scraper::{Html, Selector};

    #[test]
    fn description_preserves_markup_and_section_spacing() {
        let doc = Html::parse_fragment(
            "<div>A <strong>bold</strong> <a href='/manga/a'>link</a><br>next</div>",
        );
        let plot = doc.select(&Selector::parse("div").unwrap()).next();
        let base = Url::parse("https://example.org").unwrap();
        assert_eq!(
            description(
                plot,
                &base,
                Some(4.245),
                Some(2),
                Some("12".into()),
                Some("2025".into()),
                Some("Foo / Foo; Bar".into())
            )
            .as_deref(),
            Some(
                "★★★★☆ 4.25 (2)\n\nA **bold** [link](https://example.org/manga/a)\nnext\n\n**View:** 12 · **Release:** 2025\n\n**Alternative Names:**\n- Foo\n- Bar"
            ),
        );
        assert_eq!(rating_text(4.26, None), "★★★★✬ 4.26");
    }
}
