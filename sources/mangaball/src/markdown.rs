use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

static BLOCK_MARKER: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:\s|$)|[-+](?:\s|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
});
static ORDERED_MARKER: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t]|$)"));

const SEPARATOR: &str = "---";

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

pub(crate) fn escape(text: &str) -> String {
    escape_backticks(&escape_syntax(text))
}

fn rating_text(rating: f64, votes: Option<i32>) -> String {
    let halves = (rating - 0.5).ceil().clamp(0.0, 10.0);
    let halves = (0..=10)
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

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    fn add(&mut self, section: String) {
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
    }

    pub(crate) fn rating(&mut self, rating: Option<f64>, votes: Option<i32>) {
        let Some(rating) = rating.filter(|value| value.is_finite()) else {
            return;
        };
        let text = rating_text(rating, votes);
        self.add(text);
    }

    pub(crate) fn separator(&mut self) {
        self.add(SEPARATOR.to_owned());
    }

    pub(crate) fn markdown(&mut self, text: Option<&str>) {
        let text = text.map_or_else(String::new, |text| text.trim().to_owned());
        self.add(text);
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape)
            .collect::<Vec<_>>();
        if items.is_empty() {
            return;
        }
        let mut section = format!("**{}:**", escape("Alternative Names"));
        for item in items {
            section.push_str("\n- ");
            section.push_str(&item);
        }
        self.add(section);
    }

    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::new();
        for section in self.sections {
            if section == SEPARATOR && kept.last().is_none_or(|last| last == SEPARATOR) {
                continue;
            }
            kept.push(section);
        }
        if kept.last().is_some_and(|last| last == SEPARATOR) {
            kept.pop();
        }
        (!kept.is_empty()).then(|| kept.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_ratings_like_the_app() {
        assert_eq!(rating_text(9.8, Some(26)), "★★★★★ 9.8 (26)");
        assert_eq!(rating_text(9.05, Some(64)), "★★★★✬ 9.05 (64)");
        assert_eq!(rating_text(4.26, None), "★★☆☆☆ 4.26");
        assert_eq!(rating_text(0.0, None), "☆☆☆☆☆ 0");
        assert_eq!(rating_text(10.0, None), "★★★★★ 10");
    }

    #[test]
    fn drops_leading_and_repeated_separators() {
        let mut builder = MarkdownDescription::default();
        builder.separator();
        builder.markdown(Some("plot"));
        builder.separator();
        builder.separator();
        builder.alt_titles(&["Alt".to_owned(), "Alt".to_owned(), " ".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("plot\n\n---\n\n**Alternative Names:**\n- Alt")
        );
    }

    #[test]
    fn escapes_markdown_syntax_in_plain_text() {
        assert_eq!(escape("a * b [c] <d>"), "a \\* b \\[c\\] \\<d>");
    }
}
