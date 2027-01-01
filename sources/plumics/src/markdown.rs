use std::fmt::Write;
use std::sync::LazyLock;

use regex::Regex;

static INDENT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static INLINE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());

pub(crate) struct Builder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
            last_is_rating: false,
        }
    }

    pub(crate) fn rating(mut self, rating: Option<f32>, max: i32, votes: Option<i32>) -> Self {
        let Some(rating) = rating.filter(|value| value.is_finite()) else {
            return self;
        };
        let value = f64::from(rating);
        let mut text = format!("{} {}", stars(value, max), format_rating(value));
        if let Some(votes) = votes {
            let _formatted = write!(text, " ({votes})");
        }
        self.sections.push(text);
        self.last_is_inline = false;
        self.last_is_rating = true;
        self
    }

    pub(crate) fn description(mut self, text: Option<&str>) -> Self {
        let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
            return self;
        };
        self.sections.push(escape_markdown(text));
        self.last_is_inline = false;
        self.last_is_rating = false;
        self
    }

    pub(crate) fn field(mut self, label: &str, value: Option<&str>) -> Self {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return self;
        };
        let text = format!("**{}:** {}", escape_markdown(label), escape_markdown(value));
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

    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let unindented = INDENT_RE.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, "").into_owned(),
    );
    let inline = INLINE_RE.as_ref().map_or_else(
        || unindented.clone(),
        |regex| regex.replace_all(&unindented, "\\$0").into_owned(),
    );
    escape_block_markers(&escape_backticks(&inline))
}

fn escape_block_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_line_start(line));
    }
    out
}

fn escape_line_start(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    for marker in ['-', '+'] {
        if let Some(rest) = line.strip_prefix(marker)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return format!("\\{line}");
        }
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if !line.is_empty()
        && line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(marker @ ('.' | ')')) = rest.chars().next() {
            let after = &rest[marker.len_utf8()..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return format!("{}\\{}{}", &line[..digits], marker, after);
            }
        }
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
    let mut remaining = text.matches('`').count();
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '`' {
            remaining -= 1;
            if remaining > 0 {
                out.push('\\');
            }
        }
        out.push(character);
    }
    out
}

pub(crate) fn stars(rating: f64, max: i32) -> String {
    let halves = (rating * 10.0 / f64::from(max) - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10 right after"
    )]
    let rounded = halves as i32;
    let clamped = rounded.clamp(0, 10);
    let full = clamped / 2;
    let half = clamped % 2;
    let empty = 5 - (clamped + 1) / 2;
    let mut out = String::new();
    for _ in 0..full {
        out.push('★');
    }
    for _ in 0..half {
        out.push('✬');
    }
    for _ in 0..empty {
        out.push('☆');
    }
    out
}

pub(crate) fn format_rating(value: f64) -> String {
    let text = format!("{value}");
    if text.contains(['e', 'E']) {
        return trim_zeros(&format!("{value:.2}"));
    }
    let negative = text.starts_with('-');
    let digits: String = text
        .chars()
        .filter(|character| character.is_ascii_digit() || *character == '.')
        .collect();
    let (int_part, frac_part) = digits.split_once('.').map_or_else(
        || (digits.clone(), String::new()),
        |(int, frac)| (int.to_owned(), frac.to_owned()),
    );
    let mut frac: Vec<char> = frac_part.chars().collect();
    while frac.len() < 3 {
        frac.push('0');
    }
    let round_up = frac.get(2).is_some_and(|&d| d >= '5');
    let mut kept: Vec<char> = int_part.chars().collect();
    let mut int_len = kept.len();
    kept.extend(frac.iter().take(2));
    if round_up {
        let mut position = kept.len();
        loop {
            if position == 0 {
                kept.insert(0, '1');
                int_len += 1;
                break;
            }
            position -= 1;
            let Some(digit) = kept.get_mut(position) else {
                break;
            };
            if *digit == '9' {
                *digit = '0';
            } else {
                let next = u32::from(*digit) - u32::from(b'0') + 1;
                *digit = char::from_u32(u32::from(b'0') + next).unwrap_or('0');
                break;
            }
        }
    }
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    let (whole, fraction) = kept.split_at(int_len);
    out.extend(whole);
    out.push('.');
    out.extend(fraction);
    trim_zeros(&out)
}

fn trim_zeros(text: &str) -> String {
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{Builder, escape_markdown, format_rating, stars};

    #[test]
    fn formats_the_rating_to_two_decimals() {
        assert_eq!(format_rating(4.299_999_952_316_284), "4.3");
        assert_eq!(format_rating(5.0), "5");
        assert_eq!(format_rating(4.125), "4.13");
        assert_eq!(format_rating(9.996), "10");
        assert_eq!(format_rating(0.0), "0");
    }

    #[test]
    fn draws_five_stars_with_halves() {
        assert_eq!(stars(4.299_999_952_316_284, 5), "★★★★✬");
        assert_eq!(stars(5.0, 5), "★★★★★");
        assert_eq!(stars(0.0, 5), "☆☆☆☆☆");
        assert_eq!(stars(7.0, 10), "★★★✬☆");
    }

    #[test]
    fn escapes_markdown_in_plain_text() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
        assert_eq!(escape_markdown("- item\n# head"), "\\- item\n\\# head");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(
            escape_markdown("one `two` three `four"),
            "one \\`two\\` three `four"
        );
    }

    #[test]
    fn joins_a_rating_a_description_and_a_field() {
        let text = Builder::new()
            .rating(Some(4.3), 5, Some(4))
            .description(Some("Some text."))
            .field("Publisher", Some("NEA Éditions"))
            .build();
        assert_eq!(
            text.as_deref(),
            Some("★★★★✬ 4.3 (4)\n\nSome text.\n\n**Publisher:** NEA Éditions")
        );
        assert_eq!(Builder::new().build(), None);
    }
}
