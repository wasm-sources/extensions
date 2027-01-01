use std::collections::HashSet;

pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl MarkdownBuilder {
    #[must_use]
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

    pub(crate) fn rating(
        &mut self,
        rating: Option<f64>,
        max: i32,
        votes: Option<i32>,
    ) -> &mut Self {
        let Some(value) = rating.filter(|v| v.is_finite()) else {
            return self;
        };
        let stars = rating_stars(value, max);
        let number = format_rating(value);
        let suffix = votes.map_or_else(String::new, |count| format!(" ({count})"));
        self.add(Some(format!("{stars} {number}{suffix}")));
        self.last_is_rating = true;
        self
    }

    pub(crate) fn info(&mut self, fact: Option<&str>) -> &mut Self {
        let text = fact
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(escape_markdown);
        self.add_inline(text);
        self
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        let escaped = text.map(str::trim).map(escape_markdown);
        self.add(escaped);
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .filter(|t| seen.insert((*t).to_owned()))
            .map(escape_markdown)
            .filter(|t| !t.trim().is_empty())
            .collect();
        if !items.is_empty() {
            let mut out = format!("**{}:**", escape_markdown(label));
            for item in items {
                out.push_str("\n- ");
                out.push_str(&item);
            }
            self.add(Some(out));
        }
        self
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

#[must_use]
pub(crate) fn rating_stars(rating: f64, max: i32) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=10.0"
    )]
    let halves = (rating * 10.0 / f64::from(max) - 0.5)
        .ceil()
        .clamp(0.0, 10.0) as usize;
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

fn format_rating(value: f64) -> String {
    let neg = value.is_sign_negative() && value != 0.0;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "ratings are small finite numbers"
    )]
    let scaled = (value.abs() * 100.0 + 0.5).floor() as u64;
    let whole = scaled / 100;
    let frac = scaled % 100;
    let sign = if neg && scaled > 0 { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else if frac.is_multiple_of(10) {
        format!("{sign}{whole}.{}", frac / 10)
    } else {
        format!("{sign}{whole}.{frac:02}")
    }
}

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    let syntax = escape_markdown_syntax(input);
    escape_markdown_backticks(&syntax)
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        out.push_str(&escape_block_prefix(&escaped));
    }
    out
}

fn escape_block_prefix(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '+')
    {
        let rest = &line[first.len_utf8()..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '=' | ':' | '|' | '~')
        && line
            .chars()
            .all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(marker) = rest.chars().next()
            && matches!(marker, '.' | ')')
        {
            let after = &rest[1..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return format!("{}\\{rest}", &line[..digits]);
            }
        }
    }
    line.to_owned()
}

fn escape_markdown_backticks(input: &str) -> String {
    let Some(last_tick) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len() + 2);
    for (idx, ch) in input.char_indices() {
        if ch == '`' && idx < last_tick {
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
    fn rating_stars_and_numbers_match_kotlin() {
        assert_eq!(rating_stars(4.66, 5), "★★★★✬");
        assert_eq!(rating_stars(5.0, 5), "★★★★★");
        assert_eq!(rating_stars(4.5, 5), "★★★★✬");
        assert_eq!(format_rating(4.66), "4.66");
        assert_eq!(format_rating(5.0), "5");
        assert_eq!(format_rating(4.5), "4.5");
        assert_eq!(format_rating(4.665), "4.67");
    }

    #[test]
    fn builder_formats_rating_info_and_description() {
        let mut builder = MarkdownBuilder::new();
        builder
            .rating(Some(4.66), 5, Some(47))
            .info(Some("Año: 6"))
            .description(Some("Synopsis text"));
        assert_eq!(
            builder.build().as_deref(),
            Some("★★★★✬ 4.66 (47)\nAño: 6\n\nSynopsis text")
        );
    }

    #[test]
    fn escape_markdown_handles_blocks_and_backticks() {
        assert_eq!(escape_markdown("  *hi*"), "\\*hi\\*");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
        assert_eq!(escape_markdown("single `"), "single `");
    }
}
