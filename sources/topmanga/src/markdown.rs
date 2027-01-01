use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn escape_markdown_syntax(input: &str) -> String {
    let without_indent = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    without_indent
        .split('\n')
        .map(escape_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_line(line: &str) -> String {
    let mut escaped = String::with_capacity(line.len());
    for ch in line.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    if is_block_start(&escaped) {
        return format!("\\{escaped}");
    }
    let bytes = escaped.as_bytes();
    let digits = bytes.iter().take_while(|&&b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && escaped[digits + 1..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        return format!("{}\\{}", &escaped[..digits], &escaped[digits..]);
    }
    escaped
}

fn is_block_start(line: &str) -> bool {
    let bytes = line.as_bytes();
    match bytes.first() {
        Some(b'>') => true,
        Some(b'#') => {
            let hashes = bytes.iter().take_while(|&&b| b == b'#').count();
            (1..=6).contains(&hashes)
                && line[hashes..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        }
        Some(b'~') => line.starts_with("~~~"),
        Some(b'-' | b'=' | b':' | b'|')
            if bytes
                .iter()
                .all(|&b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t')) =>
        {
            true
        }
        Some(b'-' | b'+') => line[1..].chars().next().is_none_or(char::is_whitespace),
        _ => false,
    }
}

fn escape_backticks(input: &str) -> String {
    input
        .split('\n')
        .map(|line| {
            let Some(last) = line.rfind('`') else {
                return line.to_owned();
            };
            let mut out = String::with_capacity(line.len());
            for (index, ch) in line.char_indices() {
                if ch == '`' && index < last {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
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

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=10 before the cast"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5usize.saturating_sub(halves.div_ceil(2));
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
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

const SEPARATOR: &str = "---";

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

    pub(crate) fn rating(&mut self, value: Option<f64>, max: f64, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let mut text = format!(
            "{} {}",
            rating_stars(value, max),
            format_rating_number(value)
        );
        if let Some(votes) = votes {
            let _formatted = write!(text, " ({votes})");
        }
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let joined = facts
            .iter()
            .flatten()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        if !joined.is_empty() {
            self.add_inline(Some(joined));
        }
    }

    pub(crate) fn separator(&mut self) {
        self.add(Some(SEPARATOR.to_owned()));
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|text| escape_markdown(text.trim())));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut seen: Vec<String> = Vec::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| {
                if seen.iter().any(|seen| seen == title) {
                    false
                } else {
                    seen.push((*title).to_owned());
                    true
                }
            })
            .map(escape_markdown)
            .collect();
        self.add(markdown_list(label, &items));
    }

    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::with_capacity(self.sections.len());
        for section in self.sections {
            if section != SEPARATOR || (kept.last().is_some_and(|last| last != SEPARATOR)) {
                kept.push(section);
            }
        }
        if kept.last().is_some_and(|last| last == SEPARATOR) {
            kept.pop();
        }
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rating_gets_its_own_line_and_the_facts_follow_it() {
        let mut description = MarkdownDescription::default();
        description.rating(Some(4.4), 5.0, None);
        description.info(&[Some("55 chapters".to_owned()), Some("2024".to_owned())]);
        description.separator();
        description.description(Some(" story "));
        description.alt_titles(&["My Harem Revenge".to_owned()], "Alternative Names");
        assert_eq!(
            description.build().unwrap_or_default(),
            "★★★★✬ 4.4\n55 chapters · 2024\n\n---\n\nstory\n\n**Alternative Names:**\n- My Harem Revenge"
        );
    }

    #[test]
    fn votes_are_shown_when_present() {
        let mut description = MarkdownDescription::default();
        description.rating(Some(4.0), 5.0, Some(12));
        assert_eq!(description.build().unwrap_or_default(), "★★★★☆ 4 (12)");
    }
}
