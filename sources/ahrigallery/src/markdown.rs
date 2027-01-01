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
    let indented = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    let inline = MARKDOWN_INLINE.as_ref().map_or_else(
        || indented.clone(),
        |regex| regex.replace_all(&indented, r"\$0").into_owned(),
    );
    let blocks = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || inline.clone(),
        |regex| regex.replace_all(&inline, r"\$0").into_owned(),
    );
    let ordered = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || blocks.clone(),
        |regex| regex.replace_all(&blocks, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&ordered)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (index, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before cast"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5usize.saturating_sub(halves.div_ceil(2)))
    )
}

fn format_rating_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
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
        match (self.last_is_rating, self.last_is_inline) {
            (true, _) => {
                if let Some(last) = self.sections.last_mut() {
                    last.push('\n');
                    last.push_str(&text);
                }
            }
            (false, true) => {
                if let Some(last) = self.sections.last_mut() {
                    last.push_str(" · ");
                    last.push_str(&text);
                }
            }
            (false, false) => self.sections.push(text),
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, value: Option<f64>, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let votes = votes.map_or_else(String::new, |votes| format!(" ({votes})"));
        let text = format!(
            "{} {}{votes}",
            rating_stars(value, 10.0),
            format_rating_number(value)
        );
        self.add(Some(text));
        self.last_is_rating = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(Some(joined));
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(formatted);
    }

    pub(crate) fn field_values(&mut self, label: &str, values: &[String]) {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        self.field(label, Some(&joined));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        self.add(markdown_list("Alternative Names", &items));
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

#[cfg(test)]
mod tests {
    use super::{MarkdownDescription, escape_markdown, rating_stars};

    #[test]
    fn stars_follow_the_rating() {
        assert_eq!(rating_stars(9.0, 10.0), "★★★★✬");
        assert_eq!(rating_stars(10.0, 10.0), "★★★★★");
        assert_eq!(rating_stars(0.0, 10.0), "☆☆☆☆☆");
    }

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("[Fanbox] a_b"), r"\[Fanbox\] a\_b");
    }

    #[test]
    fn inline_sections_share_one_line() {
        let mut builder = MarkdownDescription::default();
        builder.rating(Some(9.0), Some(1952));
        builder.info(&[Some("Chinese"), Some("1160 pages")]);
        builder.field("Favorites", Some("63168"));
        builder.alt_titles(&["[Fanbox] Caisan".to_owned()]);
        assert_eq!(
            builder.build().unwrap(),
            "★★★★✬ 9 (1952)\nChinese · 1160 pages · **Favorites:** 63168\n\n**Alternative Names:**\n- \\[Fanbox\\] Caisan"
        );
    }
}
