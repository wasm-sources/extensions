use std::fmt::Write as _;

const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownDescription {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn add(&mut self, section: Option<&str>) -> &mut Self {
        let Some(section) = section.filter(|text| !text.trim().is_empty()) else {
            return self;
        };
        self.sections.push(section.to_owned());
        self.last_is_inline = false;
        self.last_is_rating = false;
        self
    }

    fn add_inline(&mut self, text: Option<String>) -> &mut Self {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return self;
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
        self
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        let escaped = text.map(|text| escape_markdown(text.trim()));
        match escaped {
            Some(escaped) if !escaped.trim().is_empty() => {
                self.sections.push(escaped);
                self.last_is_inline = false;
                self.last_is_rating = false;
            }
            _ => {}
        }
        self
    }

    pub(crate) fn rating(
        &mut self,
        rating: Option<f64>,
        max: u32,
        votes: Option<i64>,
    ) -> &mut Self {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return self;
        };
        let mut text = format!("{} {}", rating_stars(value, max), decimal_text(value));
        if let Some(count) = votes {
            let _formatted = write!(text, " ({count})");
        }
        self.add(Some(&text));
        self.last_is_inline = false;
        self.last_is_rating = true;
        self
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) -> &mut Self {
        let text = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(text)
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let joined = facts
            .iter()
            .flatten()
            .map(|fact| escape_markdown(fact.trim()))
            .filter(|fact| !fact.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        if joined.is_empty() {
            return self;
        }
        self.add_inline(Some(joined))
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen = std::collections::HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        if items.is_empty() {
            return self;
        }
        let section = format!(
            "**{}:**\n{}",
            escape_markdown(label),
            items
                .iter()
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        self.add(Some(&section))
    }

    #[must_use]
    pub(crate) fn build(&self) -> Option<String> {
        let mut kept: Vec<&String> = Vec::new();
        for section in &self.sections {
            if section == SEPARATOR
                && (kept.is_empty() || kept.last().is_some_and(|s| *s == SEPARATOR))
            {
                continue;
            }
            kept.push(section);
        }
        if kept.last().is_some_and(|section| *section == SEPARATOR) {
            kept.pop();
        }
        let joined = kept
            .iter()
            .map(|section| section.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        Some(joined).filter(|text| !text.is_empty())
    }
}

#[must_use]
pub(crate) fn rating_stars(rating: f64, max: u32) -> String {
    let halves = f64::from(max);
    let raw = (rating * 10.0 / halves - 0.5).ceil();
    let halves = if raw.is_finite() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is clamped to 0..=10 before casting"
        )]
        let clamped = raw.clamp(0.0, 10.0) as usize;
        clamped
    } else {
        0
    };
    let mut out = String::new();
    for _ in 0..halves / 2 {
        out.push('★');
    }
    if halves % 2 == 1 {
        out.push('✬');
    }
    for _ in 0..5_usize.saturating_sub(halves.div_ceil(2)) {
        out.push('☆');
    }
    out
}

fn decimal_text(value: f64) -> String {
    let scaled = (value * 100.0).round() / 100.0;
    let mut text = format!("{scaled:.2}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

#[must_use]
pub(crate) fn escape_markdown(text: &str) -> String {
    let stripped: Vec<String> = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']).to_owned())
        .collect();
    let mut out = String::with_capacity(text.len());
    for (index, line) in stripped.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_line(line));
    }
    escape_backticks(&out)
}

fn escape_line(line: &str) -> String {
    let escaped = escape_inline(line);
    match block_marker(&escaped) {
        Some(position) => {
            let mut out = escaped;
            out.insert(position, '\\');
            out
        }
        None => escaped,
    }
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

fn block_marker(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let first = *bytes.first()?;
    let rest_is_space = |index: usize| bytes.get(index).is_none_or(u8::is_ascii_whitespace);
    if first == b'>' {
        return Some(0);
    }
    if first == b'#' {
        let hashes = bytes.iter().take_while(|byte| **byte == b'#').count();
        if hashes <= 6 && rest_is_space(hashes) {
            return Some(0);
        }
    }
    if (first == b'-' || first == b'+') && rest_is_space(1) {
        return Some(0);
    }
    if line.starts_with("~~~") {
        return Some(0);
    }
    if b"-=:|~".contains(&first) && bytes.iter().all(|byte| b"-=:|~ \t".contains(byte)) {
        return Some(0);
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && let Some(marker) = bytes.get(digits)
        && (*marker == b'.' || *marker == b')')
        && rest_is_space(digits + 1)
    {
        return Some(digits);
    }
    None
}

fn escape_backticks(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if *ch == '`'
            && chars
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_uses_five_stars_with_halves() {
        assert_eq!(rating_stars(10.0, 10), "★★★★★");
        assert_eq!(rating_stars(9.7, 10), "★★★★★");
        assert_eq!(rating_stars(9.0, 10), "★★★★✬");
        assert_eq!(rating_stars(0.0, 10), "☆☆☆☆☆");
    }

    #[test]
    fn decimal_text_drops_trailing_zeros() {
        assert_eq!(decimal_text(9.7), "9.7");
        assert_eq!(decimal_text(9.0), "9");
        assert_eq!(decimal_text(8.25), "8.25");
    }

    #[test]
    fn escaping_protects_markdown_syntax() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("# head"), "\\# head");
        assert_eq!(escape_markdown("1. step"), "1\\. step");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("a `code` b"), "a \\`code` b");
    }

    #[test]
    fn builder_matches_the_reference_layout() {
        let mut builder = MarkdownDescription::new();
        builder
            .description(Some("Story"))
            .rating(Some(9.7), 10, Some(542))
            .field("Bookmark", Some("89.2K"))
            .field("Views", Some("81.3M"))
            .info(&[Some("Manhua".to_owned())])
            .alt_titles(
                &["One".to_owned(), "Two".to_owned()],
                "Alternative Title(s)",
            );
        assert_eq!(
            builder.build().unwrap(),
            "Story\n\n★★★★★ 9.7 (542)\n**Bookmark:** 89.2K · **Views:** 81.3M · Manhua\n\n**Alternative Title(s):**\n- One\n- Two"
        );
    }

    #[test]
    fn empty_sections_add_nothing() {
        let mut builder = MarkdownDescription::new();
        builder
            .description(Some("   "))
            .rating(None, 10, None)
            .field("Bookmark", None)
            .info(&[None]);
        assert_eq!(builder.build(), None);
    }
}
