pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_line(line.trim_start_matches([' ', '\t']), &mut out);
    }
    escape_backticks(&out)
}

fn escape_line(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let first = chars.first().copied();
    let second = chars.get(1).copied();
    let block = match first {
        Some('>') => true,
        Some('#') => {
            let hashes = chars
                .iter()
                .take_while(|character| **character == '#')
                .count();
            hashes <= 6
                && (chars.len() == hashes || chars.get(hashes).is_some_and(|c| c.is_whitespace()))
        }
        Some('-' | '+') => second.is_none_or(char::is_whitespace),
        Some('~') => chars.get(1) == Some(&'~') && chars.get(2) == Some(&'~'),
        _ => false,
    };
    let rule = !chars.is_empty()
        && chars
            .iter()
            .all(|character| "-=:|~ \t".contains(*character));
    let digits = chars
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    let list_marker = digits > 0
        && digits <= 9
        && matches!(chars.get(digits), Some('.' | ')'))
        && chars
            .get(digits + 1)
            .is_none_or(|character| character.is_whitespace());

    if block || rule {
        out.push('\\');
    }
    for (index, character) in chars.iter().enumerate() {
        if list_marker && index == digits {
            out.push('\\');
        }
        if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(*character);
    }
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('`') {
        out.push_str(&rest[..position]);
        let tail = &rest[position + 1..];
        if tail.contains('`') {
            out.push('\\');
        }
        out.push('`');
        rest = tail;
    }
    out.push_str(rest);
    out
}

pub(crate) fn rating_stars(rating: f64, max: f64) -> String {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=10 half stars"
    )]
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn decimal(value: f64) -> String {
    let rounded = format!("{value:.2}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_owned()
}

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    pub(crate) fn builder() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(mut self, section: Option<String>) -> Self {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return self;
        };
        self.sections.push(section);
        self
    }

    pub(crate) fn rating(self, rating: Option<f64>, max: u8, votes: Option<i64>) -> Self {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return self;
        };
        let mut text = format!("{} {}", rating_stars(value, f64::from(max)), decimal(value));
        if let Some(votes) = votes {
            text.push_str(" (");
            text.push_str(&votes.to_string());
            text.push(')');
        }
        self.add(Some(text))
    }

    pub(crate) fn description(self, text: Option<&str>) -> Self {
        self.add(text.map(|text| escape(text.trim())))
    }

    pub(crate) fn alt_titles<'a>(self, titles: impl IntoIterator<Item = &'a str>) -> Self {
        let mut seen: Vec<&str> = Vec::new();
        for title in titles {
            let title = title.trim();
            if !title.is_empty() && !seen.contains(&title) {
                seen.push(title);
            }
        }
        if seen.is_empty() {
            return self;
        }
        let mut list = format!("**{}:**", escape("Alternative Names"));
        for title in seen {
            list.push_str("\n- ");
            list.push_str(&escape(title));
        }
        self.add(Some(list))
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let text = self.sections.join("\n\n");
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_round_to_the_nearest_half() {
        assert_eq!(rating_stars(81.0, 100.0), "★★★★☆");
        assert_eq!(rating_stars(4.5, 5.0), "★★★★✬");
        assert_eq!(rating_stars(0.0, 5.0), "☆☆☆☆☆");
        assert_eq!(rating_stars(5.0, 5.0), "★★★★★");
    }

    #[test]
    fn escaping_protects_markdown_starts_and_inline_characters() {
        assert_eq!(escape("*bold* and [a]<b>"), "\\*bold\\* and \\[a\\]\\<b>");
        assert_eq!(
            escape("  indented\n# heading\n1. item\n---"),
            "indented\n\\# heading\n1\\. item\n\\---"
        );
        assert_eq!(escape("a `b` and `c"), "a \\`b\\` and `c");
    }

    #[test]
    fn builder_joins_sections_with_blank_lines() {
        let text = MarkdownDescription::builder()
            .rating(Some(81.0), 100, None)
            .description(Some("  hello  "))
            .alt_titles(["Alt", "Alt", " "])
            .build();
        assert_eq!(
            text.as_deref(),
            Some("★★★★☆ 81\n\nhello\n\n**Alternative Names:**\n- Alt")
        );
    }
}
