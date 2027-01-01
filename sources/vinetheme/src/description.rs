use std::collections::HashSet;

use scraper::Html;

const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct Markdown {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl Markdown {
    fn add(&mut self, section: String) {
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let joiner = if self.last_is_rating {
            Some("\n")
        } else if self.last_is_inline {
            Some(" · ")
        } else {
            None
        };
        if let (Some(joiner), Some(last)) = (joiner, self.sections.last_mut()) {
            last.push_str(joiner);
            last.push_str(&text);
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let text = match votes {
            Some(votes) => format!("{} {} ({votes})", stars(value), number(value)),
            None => format!("{} {}", stars(value), number(value)),
        };
        self.add(text);
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, text: &str) {
        self.add_inline(escape(text.trim()));
    }

    pub(crate) fn field(&mut self, label: &str, value: &str) {
        let value = value.trim();
        if !value.is_empty() {
            self.add_inline(format!("**{}:** {}", escape(label), escape(value)));
        }
    }

    pub(crate) fn separator(&mut self) {
        self.add(SEPARATOR.to_owned());
    }

    pub(crate) fn description(&mut self, text: &str) {
        self.add(escape(text.trim()));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty() && seen.insert(*title))
            .map(escape)
            .collect();
        if items.is_empty() {
            return;
        }
        let mut list = "**Alternative Names:**".to_owned();
        for item in &items {
            list.push_str("\n- ");
            list.push_str(item);
        }
        self.add(list);
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::with_capacity(self.sections.len());
        for section in self.sections {
            if section == SEPARATOR && kept.last().is_none_or(|last| last == SEPARATOR) {
                continue;
            }
            kept.push(section);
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

#[must_use]
pub(crate) fn html_text(html: &str) -> String {
    let fragment = Html::parse_fragment(html);
    let text: String = fragment.root_element().text().collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before the cast"
)]
fn stars(out_of_five: f64) -> String {
    let halves = (out_of_five * 2.0 - 0.5).ceil().clamp(0.0, 10.0) as usize;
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

fn number(value: f64) -> String {
    let text = format!("{value}");
    let (whole, fraction) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let padded = format!("{fraction}000");
    let hundredths: u64 = padded[..2].parse().unwrap_or(0);
    let round_up = u64::from(padded.as_bytes().get(2).is_some_and(|&byte| byte >= b'5'));
    let total = whole.parse::<u64>().unwrap_or(0) * 100 + hundredths + round_up;
    format!("{}.{:02}", total / 100, total % 100)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn starts_block(line: &str) -> bool {
    if line.starts_with('>') || line.starts_with("~~~") {
        return true;
    }
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hashes) && line[hashes..].chars().next().is_none_or(is_space) {
        return true;
    }
    let mut chars = line.chars();
    if matches!(chars.next(), Some('-' | '+')) && chars.next().is_none_or(is_space) {
        return true;
    }
    line.chars()
        .next()
        .is_some_and(|c| matches!(c, '-' | '=' | ':' | '|' | '~'))
        && line
            .chars()
            .all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
}

fn escape_ordered(line: &str) -> String {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let delimiter = line[digits..].chars().next();
    if (1..=9).contains(&digits)
        && matches!(delimiter, Some('.' | ')'))
        && line[digits + 1..].chars().next().is_none_or(is_space)
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

fn escape_line(line: &str) -> String {
    let inline: String = line
        .trim_start_matches([' ', '\t'])
        .chars()
        .flat_map(|c| {
            if matches!(c, '\\' | '*' | '_' | '[' | ']' | '<') {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect();
    let block = if starts_block(&inline) {
        format!("\\{inline}")
    } else {
        inline
    };
    escape_ordered(&block)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, c) in input.char_indices() {
        if c == '`' && input[index + 1..].contains('`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[must_use]
pub(crate) fn escape(input: &str) -> String {
    let lines: Vec<String> = input.split('\n').map(escape_line).collect();
    escape_backticks(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_lines_match_the_site_stars() {
        let mut md = Markdown::default();
        md.rating(Some(4.74), Some(29));
        md.field("Type", "Manhua");
        assert_eq!(
            md.build().as_deref(),
            Some("★★★★✬ 4.74 (29)\n**Type:** Manhua")
        );
        assert_eq!(stars(3.71), "★★★✬☆");
        assert_eq!(number(4.0), "4");
        assert_eq!(number(4.725), "4.73");
    }

    #[test]
    fn separators_only_survive_between_content() {
        let mut md = Markdown::default();
        md.separator();
        md.field("Origin", "Korean");
        md.separator();
        md.separator();
        assert_eq!(md.build().as_deref(), Some("**Origin:** Korean"));
    }

    #[test]
    fn escapes_markdown_syntax_only() {
        assert_eq!(escape("a*b_c"), "a\\*b\\_c");
        assert_eq!(escape("- item"), "\\- item");
        assert_eq!(escape("1. one"), "1\\. one");
        assert_eq!(escape("plain text"), "plain text");
    }
}
