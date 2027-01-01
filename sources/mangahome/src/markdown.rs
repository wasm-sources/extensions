use std::collections::HashSet;

const SEPARATOR: &str = "---";

pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownBuilder {
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
            last_is_rating: false,
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|s| !s.trim().is_empty()) else {
            return;
        };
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

    pub(crate) fn rating_with(
        &mut self,
        rating: Option<f64>,
        max: f64,
        votes: Option<i64>,
    ) -> &mut Self {
        if let Some(value) = rating.filter(|value| value.is_finite()) {
            let stars = rating_stars(value, max);
            let number = format_rating(value);
            let line = match votes {
                Some(votes) => format!("{stars} {number} ({votes})"),
                None => format!("{stars} {number}"),
            };
            self.add(Some(line));
            self.last_is_rating = true;
        }
        self
    }

    pub(crate) fn description_text(&mut self, text: Option<&str>) -> &mut Self {
        self.add(text.map(|value| escape_markdown(value.trim())));
        self
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let joined = facts
            .iter()
            .filter_map(|item| item.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline((!joined.is_empty()).then_some(joined));
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: Vec<String>, label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .into_iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && seen.insert(t.clone()))
            .map(|t| escape_markdown(&t))
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::new();
        for section in self.sections {
            if section != SEPARATOR
                || (!kept.is_empty() && kept.last().map(String::as_str) != Some(SEPARATOR))
            {
                kept.push(section);
            }
        }
        if kept.last().map(String::as_str) == Some(SEPARATOR) {
            kept.pop();
        }
        let joined = kept.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&str> = items
        .iter()
        .map(String::as_str)
        .filter(|line| !line.trim().is_empty())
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
fn format_rating(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "halves is clamped to 0.0..=10.0"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5 - halves.div_ceil(2);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    )
}
pub(crate) fn escape_markdown(input: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(input))
}
fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let escaped_inline = escape_inline(trimmed);
        out.push_str(&escape_block_start(&escaped_inline));
    }
    out
}
fn escape_inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
fn escape_block_start(line: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
    if line.starts_with('>') || line.starts_with("~~~") {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if (line.starts_with('-') || line.starts_with('+'))
        && (line.len() == 1
            || line
                .get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
    {
        return format!("\\{line}");
    }
    if matches!(
        line.as_bytes().first(),
        Some(b'-' | b'=' | b':' | b'|' | b'~')
    ) && line
        .bytes()
        .all(|b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some((prefix, suffix)) = line.split_at_checked(digits)
        && let Some(rest) = suffix.strip_prefix(['.', ')'])
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return format!("{prefix}\\{suffix}");
    }
    line.to_owned()
}
fn escape_markdown_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '`' && chars.get(idx + 1..).is_some_and(|rest| rest.contains(&'`')) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_rating_info_description_and_alt_titles() {
        let mut builder = MarkdownBuilder::new();
        builder
            .rating_with(Some(4.85), 5.0, Some(559))
            .info(&[Some("Rank #1".to_owned())])
            .description_text(Some("  A summary.  "))
            .alt_titles(
                vec!["Alt A".to_owned(), "Alt A".to_owned()],
                "Alternative Names",
            );
        assert_eq!(
            builder.build().as_deref(),
            Some(
                "\u{2605}\u{2605}\u{2605}\u{2605}\u{2605} 4.85 (559)\nRank #1\n\nA summary.\n\n**Alternative Names:**\n- Alt A"
            )
        );
    }

    #[test]
    fn skips_a_section_that_is_empty() {
        let mut builder = MarkdownBuilder::new();
        builder
            .description_text(None)
            .alt_titles(Vec::new(), "Alternative Names");
        assert_eq!(builder.build(), None);
    }

    #[test]
    fn renders_whole_and_half_stars() {
        assert_eq!(
            rating_stars(4.85, 5.0),
            "\u{2605}\u{2605}\u{2605}\u{2605}\u{2605}"
        );
        assert_eq!(
            rating_stars(8.5, 10.0),
            "\u{2605}\u{2605}\u{2605}\u{2605}\u{2606}"
        );
        assert_eq!(
            rating_stars(5.0, 10.0),
            "\u{2605}\u{2605}\u{272c}\u{2606}\u{2606}"
        );
        assert_eq!(
            rating_stars(0.0, 10.0),
            "\u{2606}\u{2606}\u{2606}\u{2606}\u{2606}"
        );
    }

    #[test]
    fn drops_the_trailing_zeros_of_a_rating() {
        assert_eq!(format_rating(4.0), "4");
        assert_eq!(format_rating(4.856), "4.86");
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("# Title *x*"), "\\# Title \\*x\\*");
    }
}
