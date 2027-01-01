use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
    let text = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&text)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (idx, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(idx + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items.iter().filter(|s| !s.trim().is_empty()).collect();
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

pub(crate) fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil();
    let halves = if halves.is_finite() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "the value is clamped to 0..=10 right after"
        )]
        let value = halves as i64;
        value.clamp(0, 10)
    } else {
        0
    };
    let mut out = String::new();
    out.push_str(&"★".repeat(usize::try_from(halves / 2).unwrap_or(0)));
    out.push_str(&"✬".repeat(usize::try_from(halves % 2).unwrap_or(0)));
    out.push_str(&"☆".repeat(usize::try_from(5 - (halves + 1) / 2).unwrap_or(0)));
    out
}

fn format_rating(value: f64) -> String {
    let rounded = format!("{value:.2}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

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

    pub(crate) fn rating(&mut self, rating: Option<f64>, max: f64, votes: Option<i32>) {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return;
        };
        let mut text = format!("{} {}", rating_stars(value, max), format_rating(value));
        if let Some(votes) = votes {
            let _formatted = std::fmt::Write::write_fmt(&mut text, format_args!(" ({votes})"));
        }
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined = facts
            .iter()
            .flatten()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(Some(joined));
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|s| escape_markdown(s.trim())));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .filter(|t| seen.insert((*t).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list(label, &items));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_half_stars_and_trims_the_rating() {
        assert_eq!(rating_stars(9.05, 10.0), "★★★★✬");
        assert_eq!(rating_stars(10.0, 10.0), "★★★★★");
        assert_eq!(rating_stars(0.0, 10.0), "☆☆☆☆☆");
        assert_eq!(format_rating(9.05), "9.05");
        assert_eq!(format_rating(9.4), "9.4");
        assert_eq!(format_rating(9.0), "9");
    }

    #[test]
    fn builds_the_rating_line_then_brief_then_alt_titles() {
        let mut md = MarkdownDescription::default();
        md.rating(Some(9.05), 10.0, Some(64));
        md.info(&[Some("2024")]);
        md.description(Some("  brief  "));
        md.alt_titles(
            &["[18+] Alt".to_owned(), "[18+] Alt".to_owned()],
            "Alternative Names",
        );
        assert_eq!(
            md.build().as_deref(),
            Some("★★★★✬ 9.05 (64)\n2024\n\nbrief\n\n**Alternative Names:**\n- \\[18+\\] Alt")
        );
    }
}
